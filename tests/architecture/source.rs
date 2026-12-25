//! Keep decision code independent of the window. Parse all target configurations.

use super::{Workspace, dependencies};
use proc_macro2::Span;
use std::error::Error;
use std::fs;
use std::path::Path;
use syn::ext::IdentExt as _;
use syn::visit::{self, Visit};
use syn::{Ident, ImplItem, Item, ReturnType, Type, UseTree, Visibility};

const DECISIONS: &[&str] = &[
    "crates/desktop/src/sidebar/tabs/sections",
    "crates/desktop/src/cycle",
    "crates/desktop/src/layout",
    "crates/desktop/src/sidebar/filter",
    "crates/desktop/src/components/navigation",
];

pub(super) fn check(workspace: &Workspace, errors: &mut Vec<String>) -> Result<(), Box<dyn Error>> {
    let root = &workspace.workspace_root;

    for owner in DECISIONS {
        let path = root.join(owner);
        if !path.with_extension("rs").is_file() && !path.join("mod.rs").is_file() {
            errors.push(format!(
                "{owner}: missing decision module. Update DECISIONS after a move."
            ));
        }
    }

    for package in &workspace.packages {
        let dir = package.manifest_path.parent().expect("package directory");
        let aliases: Vec<_> = package
            .dependencies
            .iter()
            .filter_map(dependencies::Dependency::ui_alias)
            .collect();
        check_dir(root, dir, &aliases, errors)?;
    }

    for path in ["benches/desktop", "verification/fuzz"] {
        check_dir(root, &root.join(path), &[], errors)?;
    }

    Ok(())
}

fn check_dir(
    root: &Path,
    dir: &Path,
    aliases: &[String],
    errors: &mut Vec<String>,
) -> Result<(), Box<dyn Error>> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;

        if kind.is_dir() && entry.file_name() != "target" {
            check_dir(root, &path, aliases, errors)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            let relative = path.strip_prefix(root)?;
            let file = parse(relative, &fs::read_to_string(&path)?)?;
            inspect(relative, &file, aliases, errors);
        }
    }

    Ok(())
}

fn parse(path: &Path, source: &str) -> Result<syn::File, String> {
    syn::parse_file(source)
        .map_err(|err| format!("{}:{}: {err}", path.display(), err.span().start().line))
}

fn inspect(path: &Path, file: &syn::File, aliases: &[String], errors: &mut Vec<String>) {
    let module = path.with_extension("");
    let decisions = DECISIONS.iter().any(|owner| module.starts_with(owner));
    let mut boundary = Boundary {
        path,
        decisions,
        desktop: module.starts_with("crates/desktop/src")
            && !module.iter().any(|part| part == "tests"),
        aliases,
        errors,
    };

    for item in &file.items {
        if let Item::Use(import) = item
            && matches!(import.vis, Visibility::Inherited)
        {
            boundary.check_glob(&import.tree);
        }
    }

    boundary.visit_file(file);
}

struct Boundary<'review> {
    path: &'review Path,
    decisions: bool,
    desktop: bool,
    aliases: &'review [String],
    errors: &'review mut Vec<String>,
}

impl Boundary<'_> {
    fn report(&mut self, span: Span, message: &str) {
        self.errors.push(format!(
            "{}:{}: {message}",
            self.path.display(),
            span.start().line
        ));
    }

    fn check_glob(&mut self, tree: &UseTree) {
        match tree {
            UseTree::Path(path) if path.ident != "prelude" => self.check_glob(&path.tree),
            UseTree::Group(group) => {
                for import in &group.items {
                    self.check_glob(import);
                }
            }
            UseTree::Glob(glob) => self.report(
                glob.star_token.span,
                "file-wide glob hides dependencies. Import specific items or qualify the call.",
            ),
            UseTree::Name(_) | UseTree::Rename(_) | UseTree::Path(_) => {}
        }
    }

    fn check_name(&mut self, name: &Ident) {
        if !self.decisions && !self.desktop {
            return;
        }

        let name = name.unraw();
        let identifier = name.to_string();
        if self.desktop
            && matches!(
                identifier.as_str(),
                "ApiRequest"
                    | "ServerRequest"
                    | "SessionRequest"
                    | "BlockRequest"
                    | "WindowRequest"
                    | "TerminalRequest"
                    | "FilesystemRequest"
                    | "ClientRequest"
                    | "WorkspaceReply"
                    | "framing"
                    | "workspace_request"
                    | "workspace_request_in_epoch"
                    | "read_frame"
                    | "write_frame"
                    | "read_message"
                    | "write_message"
            )
        {
            self.report(name.span(), "use a client operation in the desktop. Keep wire requests and frame handling in kade-client.");
        }
        if self.decisions
            && (name == "Desktop"
                || dependencies::is_ui_crate(&identifier)
                || self.aliases.contains(&identifier))
        {
            self.report(
                name.span(),
                "decision code cannot depend on Desktop or GPUI. Pass the values the rule needs.",
            );
        }
    }
}

fn returns_result(output: &ReturnType) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let Type::Path(path) = ty.as_ref() else {
        return false;
    };

    path.path
        .segments
        .last()
        .is_some_and(|s| s.ident.unraw() == "Result")
}

impl<'ast> Visit<'ast> for Boundary<'_> {
    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        if self.desktop && item.ident.unraw() == "WorkspaceView" {
            for field in &item.fields {
                if !matches!(field.vis, Visibility::Inherited) {
                    self.report(
                        field.ident.as_ref().map_or_else(|| item.ident.span(), Ident::span),
                        "keep workspace state private. Expose reads and operations on WorkspaceView.",
                    );
                }
            }
        }

        visit::visit_item_struct(self, item);
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if item.trait_.is_none() {
            for member in &item.items {
                if let ImplItem::Fn(method) = member
                    && method.sig.ident.unraw() == "new"
                    && returns_result(&method.sig.output)
                {
                    self.report(
                        method.sig.ident.span(),
                        "fallible constructor. Use try_new for a method that returns Result.",
                    );
                }
            }
        }

        visit::visit_item_impl(self, item);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.desktop {
            self.check_name(&call.method);
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_path_segment(&mut self, segment: &'ast syn::PathSegment) {
        self.check_name(&segment.ident);
        visit::visit_path_segment(self, segment);
    }

    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        self.check_name(&item.ident);
    }

    fn visit_use_tree(&mut self, tree: &'ast UseTree) {
        match tree {
            UseTree::Path(part) => self.check_name(&part.ident),
            UseTree::Rename(rename) => self.check_name(&rename.ident),
            UseTree::Name(name) => self.check_name(&name.ident),
            UseTree::Group(_) | UseTree::Glob(_) => {}
        }

        visit::visit_use_tree(self, tree);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn findings(source: &str) -> Vec<String> {
        inspect("crates/desktop/src/layout/action.rs", source)
    }

    fn inspect(path: &str, source: &str) -> Vec<String> {
        let path = Path::new(path);
        let mut errors = Vec::new();
        super::inspect(
            path,
            &super::parse(path, source).expect("valid example"),
            &["native_ui".into()],
            &mut errors,
        );

        errors
    }

    #[test]
    fn names_in_comments_strings_and_inline_tests_are_harmless() {
        let source = r#"
            // use gpui::Window;
            const HELP: &str = "Desktop";
            #[cfg(test)] mod tests { use super::*; }
        "#;
        assert_eq!(findings(source), Vec::<String>::new());
    }

    #[test]
    fn aliases_and_reexports_on_another_platform_still_cross_the_boundary() {
        for source in [
            "#[cfg(target_os = \"macos\")] use gpui as ui;",
            "pub use crate::window::{Desktop as State};",
            "mod nested { type Model = crate::window::Desktop; }",
            "extern crate gpui_platform as platform;",
            "pub type Frame = native_ui::Window;",
            "fn draw() { ::gpui::div(); }",
        ] {
            let errors = findings(source);
            assert_eq!(errors.len(), 1, "{source}");
            assert!(errors[0].contains("action.rs:1: decision"));
        }
    }

    #[test]
    fn the_desktop_uses_the_headless_client_for_wire_operations() {
        for source in [
            "pub use kade_protocol::api::request::{ApiRequest as Resource};",
            "use kade_protocol::api::request::BlockRequest;",
            "use kade_client::api::WorkspaceReply;",
            "use kade_protocol::api::framing as api;",
            "#[cfg(target_os = \"macos\")] fn read() { wire::read_frame(stream); }",
            "use kade_protocol::frame::write_message as send;",
            "fn send() { host.workspace_request_in_epoch(&command, epoch); }",
            "fn call() { host.workspace_request(&request); }",
        ] {
            let errors = inspect("crates/desktop/src/session/attachment.rs", source);
            assert_eq!(errors.len(), 1, "{source}: {errors:?}");
            assert!(errors[0].contains("kade-client"));
            for path in [
                "crates/client/src/host/connection.rs",
                "crates/desktop/src/session/tests.rs",
                "crates/desktop/src/session/tests/attachment.rs",
                "crates/desktop/tests/desktop.rs",
            ] {
                assert!(inspect(path, source).is_empty(), "{path}");
            }
        }
    }

    #[test]
    fn only_inherent_fallible_constructors_need_try_new() {
        let valid = r"
            impl Pane {
                fn new() -> Self { Self }
                fn try_new() -> Result<Self, Error> { Ok(Self) }
                fn report() -> Box<Result<Self, Error>> { todo!() }
            }
            impl Create for Pane {
                fn new() -> Result<Self, Error> { Ok(Self) }
            }
        ";
        assert_eq!(findings(valid), Vec::<String>::new());

        for result in [
            "Result<Self, Error>",
            "anyhow::Result<Self>",
            "std::io::Result<Self>",
        ] {
            let source = format!(
                "#[cfg(target_os = \"macos\")] mod nested {{ impl Pane {{ fn new() -> {result} {{ todo!() }} }} }}"
            );
            let errors = findings(&source);
            assert_eq!(errors.len(), 1, "{source}");
            assert!(errors[0].contains("action.rs:1: fallible constructor"));
            assert!(errors[0].contains("try_new"));
        }
    }

    #[test]
    fn workspace_state_requires_an_operation() {
        assert_eq!(
            findings("struct WorkspaceView { tabs: Tabs }"),
            Vec::<String>::new()
        );

        let errors = findings("struct WorkspaceView { pub(crate) tabs: Tabs }");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("keep workspace state private"));
    }

    #[test]
    fn file_wide_globs_include_grouped_imports() {
        let errors = findings("use super::{self, *};");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("file-wide glob"));
    }
}
