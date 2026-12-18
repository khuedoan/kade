use super::{Publisher, cli, output, private_runtime, run, with_input, workspace};
use anyhow::Result;
use rustix::process::geteuid;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};
use tokio::process::Command;
use tokio::time;

#[tokio::test]
async fn copy_files_and_directories_requires_a_grant_and_never_overwrites() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(root, &["--allow", &client]).await?;
        let copy = |args: &[&str]| {
            let mut command = cli(root, "client", "cp", args);
            command
                .env_remove("KADE_SOCKET")
                .env("XDG_RUNTIME_DIR", root.join("client"));
            with_input(command, &host.ticket)
        };

        fs::write(root.join("release notes"), b"text\0")?;
        fs::create_dir_all(root.join("tree/empty"))?;
        fs::write(root.join("tree/.hidden"), b"data")?;
        assert!(
            !copy(&["release notes", "tree", ":"])
                .await?
                .status
                .success()
        );
        let result = copy(&["--progress", "-r", "release notes", "tree", ":"]).await?;
        let progress = String::from_utf8(result.stderr.clone())?;
        let paths = output(result)?;
        assert!(progress.contains("1/2  100%") && progress.contains("2/2  100%"));
        let items: Vec<_> = paths.lines().map(|path| format!(":{path}")).collect();
        assert_eq!(items.len(), 2);

        fs::create_dir(root.join("saved"))?;
        let download = ["-r", &items[0], &items[1], "saved"];
        let denied = with_input(cli(root, "other", "cp", &download), &host.ticket).await?;
        assert!(!denied.status.success());
        assert!(fs::read_dir(root.join("saved"))?.next().is_none());

        output(copy(&download).await?)?;
        assert_eq!(fs::read(root.join("saved/release notes"))?, b"text\0");
        assert_eq!(fs::read(root.join("saved/tree/.hidden"))?, b"data");
        assert!(root.join("saved/tree/empty").is_dir());

        fs::write(root.join("saved/release notes"), b"keep")?;
        assert!(!copy(&download).await?.status.success());
        assert_eq!(fs::read(root.join("saved/release notes"))?, b"keep");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn recursive_copy_retains_literal_unix_names_and_deep_paths() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(root, &["--allow", &client]).await?;
        let copy = |args: &[&str]| with_input(cli(root, "client", "cp", args), &host.ticket);
        let source = root.join("logs");
        let deep = "d/".repeat(70);
        fs::create_dir_all(source.join(&deep))?;
        let names = [
            "one\\part".to_owned(),
            "two\nparts".to_owned(),
            format!("{deep}{}\\tail", "a".repeat(130)),
        ];
        for name in &names {
            fs::write(source.join(name), name)?;
        }
        let remote = output(copy(&["-r", "logs", ":"]).await?)?;
        output(copy(&["-r", &format!(":{remote}"), "saved"]).await?)?;
        for name in names {
            assert_eq!(fs::read_to_string(root.join("saved").join(&name))?, name);
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_folder_copy_needs_no_archive_space_on_either_machine() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let unavailable = root.join("no-scratch");
        fs::write(&unavailable, b"not a directory")?;
        let mut publisher = Publisher::command_line(root, &["--allow", &client]);
        publisher.env("TMPDIR", &unavailable);
        let host = Publisher::launch(publisher).await?;

        let copy = |args: &[&str]| {
            let mut command = cli(root, "client", "cp", args);
            command.env("TMPDIR", &unavailable);
            with_input(command, &host.ticket)
        };

        let bytes: Vec<_> = (0..=255_u8).cycle().take(512 * 1024 + 1).collect();
        fs::create_dir(root.join("project"))?;
        fs::write(root.join("project/file"), &bytes)?;
        let remote = output(copy(&["-r", "project", ":"]).await?)?;
        output(copy(&["-r", &format!(":{remote}"), "saved"]).await?)?;
        assert_eq!(fs::read(root.join("saved/file"))?, bytes);
        assert_eq!(fs::read(unavailable)?, b"not a directory");
        Ok(())
    })
    .await?
}
