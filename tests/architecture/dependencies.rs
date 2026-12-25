//! Cargo resolves renamed and inherited packages for all targets before this check.

use super::Workspace;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct Dependency {
    name: String,
    rename: Option<String>,
    kind: Option<String>,
    target: Option<String>,
}

fn rules() -> BTreeMap<String, Vec<String>> {
    serde_json::from_str(include_str!("dependencies.json")).expect("package dependency policy")
}

pub(super) struct Exception {
    package: &'static str,
    dependency: &'static str,
    target: Option<&'static str>,
    reason: &'static str,
}

pub(super) const EXCEPTIONS: &[Exception] = &[
    Exception {
        package: "kade-cli",
        dependency: "kade-terminal",
        target: None,
        reason: "CLI integration tests decode the screen with the terminal engine.",
    },
    Exception {
        package: "kade-desktop",
        dependency: "kade-transport",
        target: Some("cfg(target_os = \"linux\")"),
        reason: "Desktop network tests start isolated endpoints.",
    },
    Exception {
        package: "kade-server",
        dependency: "kade-client",
        target: None,
        reason: "Host and publisher tests exercise the real client.",
    },
];

pub(super) fn is_ui_crate(name: &str) -> bool {
    name == "gpui" || name.starts_with("gpui_")
}

impl Dependency {
    pub(super) fn ui_alias(&self) -> Option<String> {
        let alias = self.rename.as_deref()?;
        is_ui_crate(&self.name).then(|| alias.replace('-', "_"))
    }

    fn is_test_utility(&self) -> bool {
        self.kind.as_deref() == Some("dev")
            && !self.name.starts_with("kade-")
            && !is_ui_crate(&self.name)
            && !self.name.starts_with("ghostty-vt")
    }

    fn matches(&self, package: &str, exception: &Exception) -> bool {
        package == exception.package
            && self.name == exception.dependency
            && self.kind.as_deref() == Some("dev")
            && self.rename.is_none()
            && self.target.as_deref() == exception.target
    }
}

pub(super) fn check(workspace: &Workspace, exceptions: &[Exception]) -> Vec<String> {
    let mut errors = Vec::new();
    let rules = rules();
    let mut used = vec![false; exceptions.len()];

    for package in &workspace.packages {
        let manifest = package
            .manifest_path
            .strip_prefix(&workspace.workspace_root)
            .unwrap_or(&package.manifest_path)
            .display();
        let Some(allowed) = rules.get(&package.name) else {
            errors.push(format!(
                "{manifest}: declare the dependencies of {} in tests/architecture/dependencies.json",
                package.name
            ));
            continue;
        };

        for dep in &package.dependencies {
            if dep.is_test_utility() || allowed.contains(&dep.name) {
                continue;
            }

            if let Some(index) = exceptions
                .iter()
                .position(|rule| dep.matches(&package.name, rule))
            {
                used[index] = true;
                continue;
            }

            let kind = dep.kind.as_deref().unwrap_or("runtime");
            let target = dep.target.as_deref().unwrap_or("all targets");
            let key = dep.rename.as_ref().unwrap_or(&dep.name);
            errors.push(format!(
                "{manifest}: {} cannot depend on {} ({kind}, {target}, key {key}). Move the operation to its owning layer.",
                package.name, dep.name,
            ));
        }
    }

    for (rule, found) in exceptions.iter().zip(used) {
        if !found {
            errors.push(format!(
                "Remove the obsolete dev exception for {} -> {}. {}",
                rule.package, rule.dependency, rule.reason,
            ));
        }
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::{Dependency, Exception};
    use crate::{Package, Workspace};
    use std::path::PathBuf;
    use std::{mem, slice};

    fn exceptions() -> &'static [Exception] {
        slice::from_ref(
            super::EXCEPTIONS
                .iter()
                .find(|rule| rule.package == "kade-server")
                .unwrap(),
        )
    }

    fn server() -> Workspace {
        Workspace {
            workspace_root: PathBuf::from("root"),
            packages: vec![Package {
                name: "kade-server".into(),
                manifest_path: PathBuf::from("root/crates/server/Cargo.toml"),
                targets: Vec::new(),
                dependencies: vec![Dependency {
                    name: "kade-client".into(),
                    kind: Some("dev".into()),
                    rename: None,
                    target: None,
                }],
            }],
        }
    }

    #[test]
    fn the_server_uses_the_terminal_engine_for_ghostty_access() {
        let mut workspace = server();
        let dep = &mut workspace.packages[0].dependencies[0];
        dep.name = "ghostty-vt".into();
        dep.kind = None;
        assert_eq!(super::check(&workspace, &[]).len(), 1);
        workspace.packages[0].name = "kade-terminal".into();
        assert_eq!(super::check(&workspace, &[]), Vec::<String>::new());
    }

    #[test]
    fn only_the_transport_can_ship_iroh() {
        let mut workspace = server();
        for name in ["iroh", "iroh-relay"] {
            let dep = &mut workspace.packages[0].dependencies[0];
            dep.name = name.into();
            dep.rename = Some("network".into());
            dep.target = Some("cfg(target_os = \"linux\")".into());
            dep.kind = Some("dev".into());
            assert_eq!(super::check(&workspace, &[]), Vec::<String>::new());
            workspace.packages[0].dependencies[0].kind = None;
            assert_eq!(super::check(&workspace, &[]).len(), 1);
        }
    }

    #[test]
    fn an_exception_expires_with_the_edge_it_describes() {
        let mut workspace = server();
        assert_eq!(super::check(&workspace, exceptions()), Vec::<String>::new());

        let deps = mem::take(&mut workspace.packages[0].dependencies);
        assert!(super::check(&workspace, exceptions())[0].contains("obsolete"));
        assert_eq!(super::check(&workspace, &[]), Vec::<String>::new());

        workspace.packages[0].dependencies = deps;
        assert!(super::check(&workspace, &[])[0].contains("kade-client"));
    }

    #[test]
    fn an_alias_or_a_different_target_cannot_replace_an_exception() {
        let mut workspace = server();
        let dep = &mut workspace.packages[0].dependencies[0];
        dep.rename = Some("api".into());
        dep.kind = Some("build".into());
        dep.target = Some("cfg(target_os = \"linux\")".into());

        let errors = super::check(&workspace, exceptions());
        assert_eq!(errors.len(), 2);
        assert!(errors[0].contains("kade-client (build, cfg(target_os = \"linux\"), key api)"));
        assert!(errors[1].contains("obsolete"));
    }
}
