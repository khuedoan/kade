//! Check path resolution in separate processes with isolated home directories.

use anyhow::{Result, ensure};
use kade_paths::directories;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[test]
fn resolve_user_paths() -> Result<()> {
    if let Ok(case) = env::var("KADE_TEST_PATH_CASE") {
        return check(&case, &env::current_dir()?);
    }

    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let run = |case: &str| -> Result<()> {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args(["--exact", "resolve_user_paths"])
            .current_dir(&root)
            .env("HOME", &root)
            .env("KADE_TEST_PATH_CASE", case)
            .env_remove("KADE_IDENTITY_FILE")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_RUNTIME_DIR");
        if case != "fresh" {
            cmd.env("XDG_CONFIG_HOME", root.join("custom"));
        }
        if case == "identity" {
            cmd.env("KADE_IDENTITY_FILE", root.join("other.key"));
        }
        if matches!(case, "override" | "identity") {
            cmd.env("XDG_DATA_HOME", root.join("data"))
                .env("XDG_STATE_HOME", root.join("state"))
                .env("XDG_RUNTIME_DIR", root.join("runtime"));
        }
        let output = cmd.output()?;
        ensure!(
            output.status.success(),
            "{case}: {} {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        Ok(())
    };
    run("fresh")?;
    fs::create_dir_all(root.join("custom/kade"))?;
    fs::write(root.join("custom/kade/peer.key"), [])?;
    run("config-only")?;
    fs::create_dir_all(root.join("data/kade"))?;
    fs::write(root.join("data/kade/peer.key"), [])?;
    run("override")?;
    run("identity")
}

fn check(case: &str, root: &Path) -> Result<()> {
    assert_eq!(kade_paths::home()?, root, "{case}");
    let downloads = kade_paths::downloads().expect("a home directory is available");
    assert!(downloads.starts_with(root), "{}", downloads.display());
    assert_eq!(
        Path::new(&directories::list("~", false)?.path),
        root,
        "{case}"
    );
    match case {
        "fresh" | "config-only" => {
            let config = if case == "fresh" { ".config" } else { "custom" };
            assert_eq!(
                kade_paths::config()?,
                root.join(config).join("kade"),
                "{case}"
            );
            assert_eq!(
                kade_paths::identity()?,
                root.join(".local/share/kade/peer.key"),
                "{case}"
            );
            assert_eq!(
                kade_paths::hosts()?,
                root.join(".local/share/kade/hosts"),
                "{case}"
            );
            assert_eq!(
                kade_paths::desktop()?,
                root.join(".local/state/kade/desktop"),
                "{case}"
            );
        }
        "override" | "identity" => {
            let key = if case == "identity" {
                "other.key"
            } else {
                "data/kade/peer.key"
            };
            assert_eq!(
                kade_paths::device_grants()?,
                root.join(format!("{key}.paired.json")),
                "{case}"
            );
            assert_eq!(
                kade_paths::shared_hosts()?,
                root.join(format!("{key}.hosts.json")),
                "{case}"
            );
            assert_eq!(kade_paths::hosts()?, root.join("data/kade/hosts"), "{case}");
            assert_eq!(kade_paths::identity()?, root.join(key), "{case}");
            assert_eq!(
                kade_paths::desktop()?,
                root.join("state/kade/desktop"),
                "{case}"
            );
            assert_eq!(
                kade_paths::workspace_dir(),
                Some(root.join("runtime/kade")),
                "{case}"
            );
        }
        _ => unreachable!(),
    }
    Ok(())
}
