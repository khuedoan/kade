use super::{Publisher, cli, output, private_runtime, run, with_input, workspace};
use anyhow::Result;
use rustix::process::geteuid;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};
use tokio::process::Command;
use tokio::time;

fn set_metadata(path: &Path, mode: u32, modified: SystemTime) -> Result<()> {
    let file = fs::File::options().write(true).open(path)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.set_modified(modified)?;
    Ok(())
}

fn check_metadata(path: &Path, mode: u32, modified: SystemTime) -> Result<()> {
    let metadata = fs::metadata(path)?;
    assert_eq!(metadata.mode() & 0o7777, mode, "{}", path.display());
    assert_eq!(metadata.modified()?, modified, "{}", path.display());
    Ok(())
}

#[tokio::test]
async fn selected_unix_names_survive_upload_and_wildcard_download() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let client = output(run(&root, "client", &["id"], "").await?)?;
        let inbox = root.join("inbox\t\r\\");
        kade_paths::private_directory(&inbox)?;
        let host = Publisher::serve(
            &root,
            &["--allow", &client, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let long = "界".repeat(85);
        let names = [
            long.as_str(),
            "Icon\r",
            "tab\tfile",
            "line\nfile",
            "back\\slash",
            "esc\x1b",
            "left\u{202e}right",
        ];
        for name in names {
            fs::write(root.join(name), name.as_bytes())?;
        }
        let target = format!(":{}/", inbox.display());
        let upload = names
            .into_iter()
            .chain([target.as_str()])
            .collect::<Vec<_>>();
        let uploaded = output(copy(&upload).await?)?;

        let pattern = format!(":{}/*", inbox.display());
        fs::create_dir(root.join("received"))?;
        let downloaded = output(copy(&[&pattern, "received/"]).await?)?;
        for path_list in [uploaded, downloaded] {
            assert_eq!(path_list.lines().count(), names.len(), "{path_list:?}");
            assert!(path_list.chars().all(|ch| ch == '\n' || !ch.is_control()));
            assert!(!path_list.contains('\u{202e}'));
        }
        for name in names {
            assert_eq!(fs::read(inbox.join(name))?, name.as_bytes());
            assert_eq!(fs::read(root.join("received").join(name))?, name.as_bytes());
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_keeps_file_times_and_only_the_owner_execute_bit() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let inbox = root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let host = Publisher::serve(
            &root,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let script = root.join("script");
        let saved = inbox.join("renamed");
        let target = format!(":{}", saved.display());
        let local = root.join("download");
        fs::write(&script, b"#!/bin/sh\nexit 0\n")?;
        let modified = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        set_metadata(&script, 0o7751, modified)?;

        output(copy(&["script", &target]).await?)?;
        check_metadata(&saved, 0o700, modified)?;
        output(copy(&[&target, "download"]).await?)?;
        check_metadata(&local, 0o700, modified)?;
        let private = output(copy(&["script", ":"]).await?)?;
        check_metadata(Path::new(&private), 0o700, modified)?;

        set_metadata(&script, 0o677, UNIX_EPOCH)?;
        output(copy(&["--replace", "script", &target]).await?)?;
        check_metadata(&saved, 0o600, UNIX_EPOCH)?;
        output(copy(&["--replace", &target, "download"]).await?)?;
        check_metadata(&local, 0o600, UNIX_EPOCH)?;
        assert_eq!(fs::read(local)?, fs::read(script)?);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn refresh_updates_metadata_only_after_the_whole_batch_passes() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let inbox = root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let host = Publisher::serve(
            &root,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let target = format!(":{}/", inbox.display());
        let nested = "tree/nested/script";
        let first = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        let later = first + Duration::from_nanos(100);
        fs::create_dir_all(root.join("tree/nested"))?;
        fs::write(root.join(nested), b"script")?;
        fs::write(root.join("file"), b"")?;
        set_metadata(&root.join(nested), 0o750, first)?;
        set_metadata(&root.join("file"), 0o644, first)?;
        let upload = ["-r", "tree", "file", &target];
        let refresh = ["-r", "--refresh", "tree", "file", &target];
        output(copy(&upload).await?)?;
        check_metadata(&inbox.join(nested), 0o700, first)?;
        check_metadata(&inbox.join("file"), 0o600, first)?;

        let tree = format!(":{}/tree", inbox.display());
        let file = format!(":{}/file", inbox.display());
        let saved = root.join("saved");
        fs::create_dir(&saved)?;
        output(copy(&["-r", &tree, &file, "saved/"]).await?)?;
        check_metadata(&saved.join(nested), 0o700, first)?;
        check_metadata(&saved.join("file"), 0o600, first)?;
        for directory in [inbox.join("tree/nested"), saved.join("tree/nested")] {
            fs::set_permissions(directory, fs::Permissions::from_mode(0o755))?;
        }

        set_metadata(&root.join(nested), 0o677, first)?;
        set_metadata(&root.join("file"), 0o600, later)?;
        output(copy(&upload).await?)?;
        check_metadata(&inbox.join(nested), 0o700, first)?;
        check_metadata(&inbox.join("file"), 0o600, first)?;
        fs::create_dir(root.join("blocked"))?;
        fs::write(inbox.join("blocked"), b"keep")?;
        let conflict = copy(&["-r", "--refresh", "tree", "file", "blocked", &target]).await?;
        assert!(!conflict.status.success());
        check_metadata(&inbox.join(nested), 0o700, first)?;
        check_metadata(&inbox.join("file"), 0o600, first)?;

        set_metadata(&inbox.join("file"), 0o664, first)?;
        assert!(!copy(&refresh).await?.status.success());
        check_metadata(&inbox.join(nested), 0o700, first)?;
        check_metadata(&inbox.join("file"), 0o664, first)?;
        let received_file = inbox.join("file");
        set_metadata(&received_file, 0o644, first)?;
        let before = fs::metadata(&received_file)?;
        output(copy(&refresh).await?)?;
        check_metadata(&inbox.join(nested), 0o600, first)?;
        check_metadata(&received_file, 0o644, later)?;
        let refreshed = fs::metadata(&received_file)?;
        assert_eq!(
            (refreshed.uid(), refreshed.gid()),
            (before.uid(), before.gid())
        );
        assert_eq!(
            fs::metadata(inbox.join("tree/nested"))?.mode() & 0o777,
            0o755
        );
        output(copy(&refresh).await?)?;
        assert_eq!(fs::metadata(received_file)?.ino(), refreshed.ino());

        let download = ["-r", "--refresh", &tree, &file, "saved/"];
        set_metadata(&saved.join(nested), 0o664, first)?;
        assert!(!copy(&download).await?.status.success());
        check_metadata(&saved.join(nested), 0o664, first)?;
        check_metadata(&saved.join("file"), 0o600, first)?;
        set_metadata(&saved.join(nested), 0o644, first)?;
        output(copy(&download).await?)?;
        check_metadata(&saved.join(nested), 0o644, first)?;
        check_metadata(&saved.join("file"), 0o600, later)?;
        let unchanged = fs::metadata(saved.join("file"))?.ino();
        output(copy(&download).await?)?;
        assert_eq!(fs::metadata(saved.join("file"))?.ino(), unchanged);

        fs::write(root.join(nested), b"change")?;
        set_metadata(&root.join(nested), 0o600, first)?;
        assert!(!copy(&upload).await?.status.success());
        output(copy(&refresh).await?)?;
        assert_eq!(fs::read(inbox.join(nested))?, b"change");
        output(copy(&download).await?)?;
        assert_eq!(fs::read(saved.join(nested))?, b"change");
        check_metadata(&saved.join(nested), 0o644, first)?;
        Ok(())
    })
    .await?
}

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
