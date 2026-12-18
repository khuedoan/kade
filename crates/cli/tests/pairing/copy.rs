use super::{Publisher, cli, output, private_runtime, run, with_input, workspace};
use anyhow::Result;
use rustix::process::geteuid;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};
use tokio::process::Command;
use tokio::time;

fn limited_cli(root: &Path, identity: &str) -> Command {
    let mut command = super::test_command(root, identity, "/bin/sh");
    command.args([
        "-c",
        "ulimit -Sn 64 && exec \"$@\"",
        "sh",
        env!("CARGO_BIN_EXE_kade"),
    ]);
    command
}

async fn copy_with_low_limit(prefix: &str, destination: &str) -> Result<()> {
    let (workspace, _socket) = workspace()?;
    let root = workspace.path().canonicalize()?;
    let inbox = root.join("inbox");
    kade_paths::private_directory(&inbox)?;
    let id = output(run(&root, "client", &["id"], "").await?)?;
    let mut serve = limited_cli(&root, "owner");
    serve
        .args([
            "peer",
            "serve",
            "--direct-only",
            "--session-dir",
            ".",
            "--allow",
            &id,
            "--write-dir",
        ])
        .arg(&inbox);
    let publisher = Publisher::launch(serve).await?;
    let mut copy = limited_cli(&root, "client");
    copy.arg("cp");
    let names = (0..65).map(|i| format!("file-{i}")).collect::<Vec<_>>();
    for name in &names {
        fs::write(root.join(name), name)?;
        copy.arg(format!("{prefix}{name}"));
    }
    copy.arg(destination);
    let saved = output(with_input(copy, &publisher.ticket).await?)?;
    assert_eq!(saved.lines().count(), names.len());
    for (path, name) in saved.lines().map(Path::new).zip(names) {
        if destination == ":" {
            assert!(path.starts_with(&root) && path != root.join(&name));
        } else {
            assert_eq!(path, inbox.join(&name));
        }
        assert_eq!(fs::read_to_string(path)?, name);
    }
    Ok(())
}

#[tokio::test]
async fn named_upload_with_low_soft_limit() -> Result<()> {
    copy_with_low_limit("", ":~/inbox/").await
}

#[tokio::test]
async fn private_upload_with_low_soft_limit() -> Result<()> {
    copy_with_low_limit("", ":").await
}

#[tokio::test]
async fn download_with_low_soft_limit() -> Result<()> {
    copy_with_low_limit(":~/", "inbox/").await
}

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

#[tokio::test]
async fn copy_streams_a_project_tree_with_thousands_of_files() -> Result<()> {
    time::timeout(Duration::from_secs(180), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(root, &["--allow", &client]).await?;
        let copy = |args: &[&str]| with_input(cli(root, "client", "cp", args), &host.ticket);

        let source = root.join("project");
        fs::create_dir(&source)?;
        let count = 5_100;
        for i in 0..count {
            fs::File::create(source.join(format!("member-{i}")))?;
        }
        let deep = "subproject/".repeat(40);
        let deep = Path::new(&deep).join("readme");
        fs::create_dir_all(source.join(deep.parent().unwrap()))?;
        fs::write(source.join(&deep), b"deep file")?;

        let remote = output(copy(&["-r", "project", ":"]).await?)?;
        output(copy(&["-r", "--preserve-mode", &format!(":{remote}"), "saved"]).await?)?;
        let saved = root.join("saved");
        assert_eq!(fs::read_dir(&saved)?.count(), count + 1);
        assert!(saved.join("member-5099").is_file());
        assert_eq!(fs::read(saved.join(&deep))?, b"deep file");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn named_hosts_relay_through_one_authorized_client() -> Result<()> {
    use kade_transport::iroh::address;

    time::timeout(Duration::from_secs(45), async {
        let device = private_runtime()?;
        let root = device.path();
        let id = output(run(root, "client", &["id"], "").await?)?;
        let (studio, _first_socket) = workspace()?;
        let (laptop, _second_socket) = workspace()?;
        let inbox = fs::canonicalize(laptop.path())?.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let first = Publisher::serve(studio.path(), &["--allow", &id]).await?;
        let second = Publisher::serve(
            laptop.path(),
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;

        let hosts = root.join("kade/hosts");
        kade_paths::private_directory(&hosts)?;
        for (host, label) in [(&first, "studio"), (&second, "laptop")] {
            let key = address::public_id(&host.ticket)?;
            kade_paths::install_private(
                &hosts.join(format!("{key}.host")),
                format!("{}\n{label}", host.ticket).as_bytes(),
            )?;
        }
        let invoke = |args: &[&str]| {
            let mut command = cli(root, "client", "cp", args);
            command.env("XDG_DATA_HOME", root);
            with_input(command, "")
        };
        let source = studio.path().join("report.txt");
        fs::write(&source, b"report")?;
        let modified = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        set_metadata(&source, 0o750, modified)?;
        let studio_path = format!("STUDIO:{}", source.display());
        let rejected = invoke(&[&studio_path, "laptop:/tmp/report.txt"]).await?;
        assert!(!rejected.status.success());
        let named = inbox.join("replica.txt");
        let target = format!("Laptop:{}", named.display());
        let saved = output(invoke(&[&studio_path, &target]).await?)?;
        assert_eq!(saved, named.to_str().unwrap());
        assert_eq!(fs::read(&named)?, b"report");
        check_metadata(&named, 0o700, modified)?;
        assert_eq!(output(invoke(&[&studio_path, &target]).await?)?, saved);
        fs::write(&source, b"updated")?;
        output(invoke(&["--replace", &studio_path, &target]).await?)?;
        assert_eq!(fs::read(&named)?, b"updated");
        fs::write(&source, b"report")?;
        let saved = output(invoke(&[&studio_path, "laptop:"]).await?)?;
        assert!(fs::canonicalize(&saved)?.starts_with(fs::canonicalize(laptop.path())?));
        assert_eq!(fs::read(&saved)?, b"report");
        assert_eq!(output(invoke(&[&studio_path, "laptop:"]).await?)?, saved);
        let key = address::public_id(&second.ticket)?;
        output(invoke(&[&format!("{key}:{saved}"), "copy.txt"]).await?)?;
        assert_eq!(fs::read(root.join("copy.txt"))?, b"report");

        let tree = studio.path().join("tree");
        fs::create_dir(&tree)?;
        fs::write(tree.join("script"), b"data")?;
        let before_epoch = UNIX_EPOCH - Duration::from_nanos(123_456_789);
        set_metadata(&tree.join("script"), 0o7755, before_epoch)?;
        let remote = format!("studio:{}", tree.display());
        let saved = output(invoke(&["-r", &remote, "laptop:"]).await?)?;
        check_metadata(&Path::new(&saved).join("script"), 0o700, before_epoch)?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn lua_copy_reports_progress_cancels_and_reuses_the_same_grants() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let id = output(run(root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(root, &["--allow", &id]).await?;
        let run = |identity, script| {
            let mut command = cli(root, identity, "lua", &["-e", script]);
            command.env("XDG_RUNTIME_DIR", root);
            with_input(command, &host.ticket)
        };
        fs::create_dir(root.join("tree"))?;
        fs::write(root.join("tree/code"), b"return 42")?;
        fs::write(root.join("readme"), b"test")?;
        let saved = output(
            run(
                "client",
                r#"
            local progress = {}
            local paths = kade.cp({"tree", "readme"}, ":", {
                recursive = true,
                progress = function(index, done, total)
                    assert(done <= total)
                    progress[index] = done
                end,
            })
            assert(#paths == 2 and progress[1] > 0 and progress[2] == 4)
            print(paths[1])
        "#,
            )
            .await?,
        )?;
        assert_eq!(fs::read(format!("{saved}/code"))?, b"return 42");
        fs::create_dir(root.join("checkout"))?;
        let get = format!(r#"kade.cp(":{saved}", "checkout/", {{ recursive = true }})"#);
        assert!(!run("other", &get).await?.status.success());
        output(run("client", &get).await?)?;
        assert_eq!(fs::read(root.join("checkout/tree/code"))?, b"return 42");
        output(run("client", &get).await?)?;

        fs::write(root.join("tree/code"), b"return 43")?;
        let update = format!(
            r#"kade.cp(":{}/tree", "checkout/", {{ recursive = true, refresh = true }})"#,
            root.display()
        );
        output(run("client", &update).await?)?;
        assert_eq!(fs::read(root.join("checkout/tree/code"))?, b"return 43");

        fs::write(root.join("large"), vec![b'a'; 4 * 1024 * 1024])?;
        let cancel = format!(
            r#"
            local ok, err = pcall(kade.cp, ":{}/large", "partial", {{
                progress = function() return false end,
            }})
            assert(not ok and string.find(tostring(err), "Copy canceled", 1, true))
        "#,
            root.display()
        );
        output(run("client", &cancel).await?)?;
        assert!(!root.join("partial").exists());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_failed_download_batch_leaves_no_files_and_retries_without_replacing_matches()
-> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(&root, &["--allow", &id]).await?;
        fs::write(root.join("first"), b"first")?;
        fs::create_dir(root.join("saved"))?;
        let first = format!(":{}/first", root.display());
        let second = format!(":{}/second", root.display());

        let result = with_input(
            cli(&root, "client", "cp", &[&first, &second, "saved"]),
            &host.ticket,
        )
        .await?;
        assert!(!result.status.success());
        assert_eq!(result.stdout, [] as [u8; 0]);
        assert_eq!(fs::read_dir(root.join("saved"))?.count(), 0);

        let saved = root.join("saved/first");
        fs::write(root.join("second"), b"second")?;
        let retry = || {
            with_input(
                cli(&root, "client", "cp", &[&first, &second, "saved"]),
                &host.ticket,
            )
        };
        assert_eq!(output(retry().await?)?.lines().count(), 2);
        let inode = fs::metadata(&saved)?.ino();
        assert_eq!(output(retry().await?)?.lines().count(), 2);
        assert_eq!(fs::metadata(&saved)?.ino(), inode);
        assert_eq!(fs::read(&saved)?, b"first");
        assert_eq!(fs::read(root.join("saved/second"))?, b"second");
        fs::write(&saved, b"other")?;
        assert!(!retry().await?.status.success());
        assert_eq!(fs::read(&saved)?, b"other");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn named_uploads_accept_owned_directories_with_safe_access() -> Result<()> {
    use rustix::process::getegid;
    use std::os::unix::fs::chown;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let inbox = root.join("inbox");
        fs::create_dir(&inbox)?;
        let grant = ["--allow", &id, "--write-dir", inbox.to_str().unwrap()];
        chown(&inbox, None, Some(getegid().as_raw()))?;
        fs::set_permissions(&inbox, fs::Permissions::from_mode(0o775))?;
        let mut host = Publisher::serve(&root, &grant).await?;
        let warning = host.message().await?;
        assert!(warning.contains("--write-group-tree"), "{warning}");
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        fs::write(root.join("source"), b"data")?;
        fs::write(root.join("another"), b"more data")?;
        let directory_target = format!(":{}/", inbox.display());
        for (mode, reason) in [
            (0o775, "--write-group-tree"),
            (0o757, "only this account to write"),
        ] {
            fs::set_permissions(&inbox, fs::Permissions::from_mode(mode))?;
            let failure = copy(&["source", &directory_target]).await?;
            assert!(!failure.status.success());
            let error = String::from_utf8(failure.stderr)?;
            assert!(error.contains(reason), "{error}");
            assert!(!inbox.join("source").exists());
        }
        fs::set_permissions(&inbox, fs::Permissions::from_mode(0o755))?;
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;

            output(
                Command::new("/bin/chmod")
                    .args(["+a", "everyone allow add_file,add_subdirectory"])
                    .arg(&inbox)
                    .output()?,
            )?;
            let failure = copy(&["source", &directory_target]).await?;
            assert!(!failure.status.success());
            let error = String::from_utf8(failure.stderr)?;
            assert!(error.contains("extended access rules"), "{error}");
            assert!(!inbox.join("source").exists());
            output(Command::new("/bin/chmod").arg("-N").arg(&inbox).output()?)?;
        }

        output(copy(&["source", &directory_target]).await?)?;
        assert_eq!(fs::read(inbox.join("source"))?, b"data");
        assert_eq!(fs::metadata(inbox.join("source"))?.mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&inbox)?.mode() & 0o777, 0o755);

        let child = inbox.join("child");
        let child_target = format!(":{}/", child.display());
        fs::create_dir(&child)?;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o775))?;
        assert!(!copy(&["source", &child_target]).await?.status.success());
        assert!(!child.join("source").exists());
        fs::set_permissions(&child, fs::Permissions::from_mode(0o755))?;
        output(copy(&["source", &child_target]).await?)?;
        assert_eq!(fs::read(child.join("source"))?, b"data");

        fs::set_permissions(&inbox, fs::Permissions::from_mode(0o775))?;
        assert!(!copy(&["another", &child_target]).await?.status.success());
        assert!(!child.join("another").exists());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn named_uploads_require_grants_and_keep_existing_entries() -> Result<()> {
    use std::os::unix::fs::symlink;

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

        fs::write(root.join("source"), b"new data")?;
        fs::write(root.join("outside"), b"keep")?;
        let denied = format!(":{}/outside", root.display());
        let escape = format!(":{}/../outside", inbox.display());
        for target in [&denied, &escape] {
            assert!(
                !copy(&["--replace", "source", target])
                    .await?
                    .status
                    .success()
            );
            assert_eq!(fs::read(root.join("outside"))?, b"keep");
        }

        let target = format!(":{}/output", inbox.display());
        let stranger = with_input(
            cli(&root, "stranger", "cp", &["source", &target]),
            &host.ticket,
        )
        .await?;
        assert!(!stranger.status.success());
        assert!(!inbox.join("output").exists());

        let written = output(copy(&["source", &target]).await?)?;
        assert_eq!(written, inbox.join("output").to_str().unwrap());
        fs::write(root.join("source"), b"second")?;
        assert!(!copy(&["source", &target]).await?.status.success());
        assert_eq!(fs::read(inbox.join("output"))?, b"new data");
        output(copy(&["--replace", "source", &target]).await?)?;
        assert_eq!(fs::read(inbox.join("output"))?, b"second");

        symlink(root.join("outside"), inbox.join("link"))?;
        symlink(&root, inbox.join("directory-link"))?;
        for suffix in ["link", "directory-link/elsewhere"] {
            let link = format!(":{}/{suffix}", inbox.display());
            assert!(
                !copy(&["--replace", "source", &link])
                    .await?
                    .status
                    .success()
            );
        }
        assert!(inbox.join("link").symlink_metadata()?.is_symlink());
        assert_eq!(fs::read(root.join("outside"))?, b"keep");
        assert!(!root.join("elsewhere").exists());

        fs::create_dir_all(root.join("tree/empty"))?;
        fs::write(root.join("tree/file"), b"data")?;
        let tree = format!(":{}/release", inbox.display());
        output(copy(&["-rT", "tree", &tree]).await?)?;
        assert_eq!(fs::read(inbox.join("release/file"))?, b"data");
        assert!(inbox.join("release/empty").is_dir());
        assert!(
            !copy(&["--replace", "source", &tree])
                .await?
                .status
                .success()
        );
        output(copy(&["-rT", "tree", &tree]).await?)?;

        let directory = format!(":{}/", inbox.display());
        fs::create_dir(root.join("other"))?;
        fs::write(root.join("other/source"), b"conflict")?;
        let collision = copy(&["source", "other/source", &directory]).await?;
        assert!(!collision.status.success());
        assert_eq!(collision.stdout, [] as [u8; 0]);
        assert!(!inbox.join("source").exists());
        assert!(
            !copy(&["--replace", "source", "other/source", &directory])
                .await?
                .status
                .success()
        );
        assert!(!inbox.join("source").exists());

        let paths = output(copy(&["source", "outside", &directory]).await?)?;
        assert_eq!(paths.lines().count(), 2);
        assert_eq!(fs::read(inbox.join("source"))?, b"second");
        assert_eq!(fs::read(inbox.join("outside"))?, b"keep");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_resolves_home_paths_on_the_publisher_and_checks_the_whole_replacement() -> Result<()>
{
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let home = fs::canonicalize(workspace.path())?;
        let client = private_runtime()?;
        let root = client.path();
        let id = output(run(root, "client", &["id"], "").await?)?;
        let inbox = home.join("inbox");
        fs::create_dir(&inbox)?;
        let host = Publisher::serve(
            &home,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(root, "client", "cp", args), &host.ticket);
        fs::write(root.join("first"), b"local")?;
        fs::write(root.join("second"), b"new")?;
        fs::write(inbox.join("first"), b"remote")?;
        fs::create_dir(inbox.join("second"))?;
        let upload = ["--replace", "first", "second", ":~/inbox"];
        assert!(!copy(&upload).await?.status.success());
        assert_eq!(fs::read(inbox.join("first"))?, b"remote");
        fs::remove_dir(inbox.join("second"))?;
        fs::write(inbox.join("second"), b"old")?;
        for _ in 0..2 {
            assert_eq!(output(copy(&upload).await?)?.lines().count(), 2);
            assert_eq!(fs::read(inbox.join("first"))?, b"local");
            assert_eq!(fs::read(inbox.join("second"))?, b"new");
        }

        let local = root.join("saved");
        fs::create_dir(&local)?;
        fs::write(local.join("first"), b"previous")?;
        fs::write(local.join("second"), b"previous")?;
        let rejected = ["--replace", ":inbox/first", ":./inbox/missing", "saved"];
        assert!(!copy(&rejected).await?.status.success());
        assert_eq!(fs::read(local.join("first"))?, b"previous");
        for sources in [&[":inbox/first", ":./inbox/second"][..], &[":~/inbox/*"]] {
            let mut args = vec!["--replace"];
            args.extend(sources);
            args.push("saved");
            assert_eq!(output(copy(&args).await?)?.lines().count(), 2);
            assert_eq!(fs::read(local.join("first"))?, b"local");
            assert_eq!(fs::read(local.join("second"))?, b"new");
        }
        for target in [
            ":outside",
            ":~/outside",
            ":inbox/../outside",
            ":~other/outside",
        ] {
            assert!(!copy(&["first", target]).await?.status.success());
            assert!(!home.join("outside").exists());
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_quoted_remote_pattern_selects_paths_and_keeps_links_out() -> Result<()> {
    use std::os::unix::fs::symlink;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(&root, &["--allow", &id]).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);

        for folder in ["build-a", "build-b", "elsewhere", "saved"] {
            fs::create_dir(root.join(folder))?;
        }
        for path in [
            "build-a/report1.txt",
            "build-b/report2.txt",
            "build-b/reportZ.txt",
            "build-a/.hidden.txt",
            "build-a/notes[.txt",
            "elsewhere/report3.txt",
        ] {
            fs::write(root.join(path), path)?;
        }
        symlink(root.join("elsewhere"), root.join("build-c"))?;
        symlink(
            root.join("elsewhere/report3.txt"),
            root.join("build-a/report4.txt"),
        )?;

        let pattern = format!(":{}/build-?/report[1-4].t*t", root.display());
        let result = copy(&["--progress", &pattern, "saved"]).await?;
        let progress = String::from_utf8(result.stderr.clone())?;
        assert!(progress.contains("1/2  100%") && progress.contains("2/2  100%"));
        let paths = output(result)?;
        assert_eq!(
            paths.lines().collect::<Vec<_>>(),
            [
                root.join("saved/report1.txt").to_str().unwrap(),
                root.join("saved/report2.txt").to_str().unwrap(),
            ]
        );
        assert_eq!(
            fs::read(root.join("saved/report1.txt"))?,
            b"build-a/report1.txt"
        );
        assert_eq!(
            fs::read(root.join("saved/report2.txt"))?,
            b"build-b/report2.txt"
        );
        assert_eq!(fs::read_dir(root.join("saved"))?.count(), 2);
        fs::remove_file(root.join("build-b/report2.txt"))?;
        assert_eq!(
            output(copy(&[&pattern, "saved"]).await?)?,
            root.join("saved/report1.txt").to_str().unwrap()
        );
        assert_eq!(
            fs::read(root.join("saved/report2.txt"))?,
            b"build-b/report2.txt"
        );

        let negated = format!(":{}/build-?/report[!1-4].txt", root.display());
        output(copy(&[&negated, "saved/alternate"]).await?)?;
        assert_eq!(
            fs::read(root.join("saved/alternate"))?,
            b"build-b/reportZ.txt"
        );

        let link = format!(":{}/build-c/*.txt", root.display());
        assert!(!copy(&[&link, "blocked"]).await?.status.success());
        let through_link = format!(":{}/build-c/report3.txt", root.display());
        assert!(
            !copy(&["--literal", &through_link, "blocked"])
                .await?
                .status
                .success()
        );
        assert!(!copy(&["build-c/report3.txt", ":"]).await?.status.success());
        symlink(root.join("saved"), root.join("alias"))?;
        assert!(!copy(&[&negated, "alias/through"]).await?.status.success());
        assert!(!root.join("saved/through").exists());
        let absent = format!(":{}/build-*/absent*", root.display());
        let absent = copy(&[&absent, "blocked"]).await?;
        assert!(!absent.status.success());
        let error = String::from_utf8(absent.stderr)?;
        assert!(error.contains("No files match the remote pattern") && error.contains("--literal"));
        let literal = format!(":{}/build-a/notes[.txt", root.display());
        let invalid = copy(&["--wildcard", &literal, "blocked"]).await?;
        assert!(!invalid.status.success());
        let error = String::from_utf8(invalid.stderr)?;
        assert!(error.contains("Invalid remote wildcard pattern") && error.contains("--literal"));
        assert!(!root.join("blocked").exists());
        output(copy(&[&literal, "saved"]).await?)?;
        assert_eq!(
            fs::read(root.join("saved/notes[.txt"))?,
            b"build-a/notes[.txt"
        );

        fs::write(root.join("saved/alternate"), b"local")?;
        assert!(!copy(&[&negated, "saved/alternate"]).await?.status.success());
        output(copy(&["--replace", &negated, "saved/alternate"]).await?)?;
        assert_eq!(
            fs::read(root.join("saved/alternate"))?,
            b"build-b/reportZ.txt"
        );
        symlink(root.join("saved/alternate"), root.join("link"))?;
        assert!(
            !copy(&["--replace", &literal, "link"])
                .await?
                .status
                .success()
        );
        assert!(root.join("link").symlink_metadata()?.is_symlink());
        assert_eq!(
            fs::read(root.join("saved/alternate"))?,
            b"build-b/reportZ.txt"
        );
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn bracketed_sources_prefer_exact_names_and_allow_either_spelling() -> Result<()> {
    use std::os::unix::fs::symlink;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(&root, &["--allow", &id]).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let remote = |name: &str| format!(":{}/{name}", root.display());

        for directory in [
            "[slug]",
            "[slug]/[...all]",
            "s",
            "saved",
            "literal",
            "pattern",
        ] {
            fs::create_dir(root.join(directory))?;
        }
        for name in [
            "[id].tsx",
            "i.tsx",
            "[slug]/[...all]/page.tsx",
            "[slug]/page.tsx",
            "s/page.tsx",
        ] {
            fs::write(root.join(name), name)?;
        }
        let bracketed = remote("[id].tsx");
        for (flags, destination, name) in [
            (&[][..], "saved/", "[id].tsx"),
            (&["--literal"][..], "literal/", "[id].tsx"),
            (&["--wildcard"][..], "pattern/", "i.tsx"),
        ] {
            let mut args = flags.to_vec();
            args.extend([&bracketed, destination]);
            output(copy(&args).await?)?;
            let directory = root.join(destination);
            assert_eq!(fs::read_to_string(directory.join(name))?, name);
            assert_eq!(fs::read_dir(directory)?.count(), 1);
        }
        for name in [
            "[slug]/[...all]/page.tsx",
            "[slug]/page.tsx",
            "[slug]/*.tsx",
            "*/[...all]/page.tsx",
        ] {
            let source = remote(name);
            let expected = match name {
                "[slug]/*.tsx" => "[slug]/page.tsx",
                "*/[...all]/page.tsx" => "[slug]/[...all]/page.tsx",
                _ => name,
            };
            output(copy(&["--replace", &source, "page.tsx"]).await?)?;
            assert_eq!(fs::read_to_string(root.join("page.tsx"))?, expected);
        }
        output(copy(&["-r", "-T", &remote("[slug]"), "renamed"]).await?)?;
        assert_eq!(
            fs::read_to_string(root.join("renamed/page.tsx"))?,
            "[slug]/page.tsx"
        );
        fs::remove_file(root.join("[id].tsx"))?;
        let result = copy(&["-T", &bracketed, "wildcard-result"]).await?;
        assert!(!result.status.success());
        assert!(String::from_utf8(result.stderr)?.contains("Use -T with one source"));
        output(copy(&[&bracketed, "fallback"]).await?)?;
        assert_eq!(fs::read_to_string(root.join("fallback"))?, "i.tsx");

        symlink("[slug]", root.join("[link]"))?;
        let source = remote("[link]/*.tsx");
        let rejected = copy(&[&source, "linked"]).await?;
        assert!(!rejected.status.success());
        assert!(String::from_utf8(rejected.stderr)?.contains("--follow-parents"));
        assert!(!root.join("linked").exists());
        output(copy(&["--follow-parents", &source, "linked"]).await?)?;
        assert_eq!(fs::read_to_string(root.join("linked"))?, "[slug]/page.tsx");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn canceling_a_named_replacement_preserves_the_previous_file() -> Result<()> {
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
        fs::write(inbox.join("existing"), b"original")?;
        let data = vec![17; 4 * 1024 * 1024];
        fs::write(root.join("source"), &data)?;
        let remote = format!(":{}/existing", inbox.display());
        let script = format!(
            r#"
            local ok, err = pcall(kade.cp, "source", "{remote}", {{
                replace = true,
                progress = function(index, done, total) return done < total end,
            }})
            assert(not ok and string.find(tostring(err), "Copy canceled", 1, true))
        "#
        );
        let mut command = cli(&root, "client", "lua", &["-e", &script]);
        command.env("XDG_RUNTIME_DIR", &root);
        output(with_input(command, &host.ticket).await?)?;
        time::timeout(Duration::from_secs(5), async {
            while fs::read_dir(&inbox)?.count() != 1 {
                time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        assert_eq!(fs::read(inbox.join("existing"))?, b"original");

        output(
            with_input(
                cli(&root, "client", "cp", &["--replace", "source", &remote]),
                &host.ticket,
            )
            .await?,
        )?;
        assert_eq!(fs::read(inbox.join("existing"))?, data);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn concurrent_uploads_commit_once_and_a_rebuilt_folder_receives_new_uploads() -> Result<()> {
    use std::os::unix::fs::symlink;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let inbox = root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let other = output(run(&root, "other", &["id"], "").await?)?;
        let grants = [
            "--allow",
            &id,
            "--allow",
            &other,
            "--write-dir",
            inbox.to_str().unwrap(),
        ];
        let link = root.join("linked-inbox");
        symlink(&inbox, &link)?;
        {
            let mut linked = Publisher::serve(
                &root,
                &["--allow", &id, "--write-dir", link.to_str().unwrap()],
            )
            .await?;
            assert!(linked.message().await?.contains("unavailable"));
            fs::write(root.join("attempt"), b"denied")?;
            let path = format!(":{}/attempt", link.display());
            let request = cli(&root, "client", "cp", &["attempt", &path]);
            assert!(!with_input(request, &linked.ticket).await?.status.success());
            assert!(!inbox.join("attempt").exists());
            linked.child.kill().await?;
        }
        let host = Publisher::serve(&root, &grants).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);

        fs::write(root.join("first"), b"first")?;
        fs::write(root.join("second"), b"second")?;
        let target = format!(":{}/new", inbox.display());
        let a = ["first", &target];
        let b = ["second", &target];
        let second = with_input(cli(&root, "other", "cp", &b), &host.ticket);
        let (a, b) = tokio::join!(copy(&a), second);
        let a = a?;
        let b = b?;
        assert_ne!(a.status.success(), b.status.success());
        let (expected, losing) = if a.status.success() {
            ("first", b)
        } else {
            ("second", a)
        };
        assert!(
            String::from_utf8_lossy(&losing.stderr).contains("remote destination already exists")
        );
        assert_eq!(fs::read_to_string(inbox.join("new"))?, expected);

        let former = root.join("former-inbox");
        fs::rename(&inbox, &former)?;
        symlink(&former, &inbox)?;
        let other_target = format!(":{}/later", inbox.display());
        assert!(!copy(&["first", &other_target]).await?.status.success());
        assert!(!former.join("later").exists());
        fs::remove_file(&inbox)?;
        kade_paths::private_directory(&inbox)?;
        fs::set_permissions(&inbox, fs::Permissions::from_mode(0o775))?;
        assert!(!copy(&["first", &target]).await?.status.success());
        assert!(!inbox.join("new").exists());
        fs::set_permissions(&inbox, fs::Permissions::from_mode(0o755))?;
        output(copy(&["first", &target]).await?)?;
        assert_eq!(fs::read_to_string(inbox.join("new"))?, "first");
        assert_eq!(fs::read_to_string(former.join("new"))?, expected);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn recursive_download_batches_check_every_target_before_refresh() -> Result<()> {
    use std::os::unix::fs::symlink;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let client = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(&root, &["--allow", &client]).await?;
        let tree = root.join("tree");
        fs::create_dir_all(tree.join("nested"))?;
        fs::write(tree.join("nested/child"), b"same")?;
        fs::write(tree.join("nested/stable"), b"stable")?;
        fs::create_dir(root.join("saved"))?;

        let tree_source = format!(":{}", tree.display());
        let later_source = format!(":{}/later", root.display());
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let args = ["-r", &tree_source, &later_source, "saved"];
        let refresh = ["-r", "--refresh", &tree_source, &later_source, "saved"];
        let saved = root.join("saved/tree");
        let first = copy(&args).await?;
        assert!(!first.status.success());
        assert_eq!(first.stdout, [] as [u8; 0]);
        assert_eq!(fs::read_dir(root.join("saved"))?.count(), 0);

        fs::write(root.join("later"), b"later")?;
        assert_eq!(output(copy(&args).await?)?.lines().count(), 2);
        let stable = fs::metadata(saved.join("nested/stable"))?.ino();
        fs::write(saved.join("keep"), b"local only")?;
        fs::write(tree.join("nested/missing"), b"add this")?;
        fs::create_dir(tree.join("empty"))?;
        fs::write(tree.join("nested/child"), b"diff")?;
        let conflict = copy(&args).await?;
        assert!(!conflict.status.success());
        assert_eq!(conflict.stdout, [] as [u8; 0]);
        assert!(String::from_utf8_lossy(&conflict.stderr).contains("contents differ"));
        assert!(String::from_utf8_lossy(&conflict.stderr).contains("--refresh"));
        assert!(!saved.join("empty").exists() && !saved.join("nested/missing").exists());
        assert_eq!(fs::read(saved.join("nested/child"))?, b"same");

        let later = root.join("saved/later");
        fs::remove_file(&later)?;
        fs::create_dir(&later)?;
        let conflict = copy(&refresh).await?;
        assert!(!conflict.status.success());
        assert_eq!(conflict.stdout, [] as [u8; 0]);
        assert_eq!(fs::read(saved.join("nested/child"))?, b"same");
        assert!(!saved.join("empty").exists());
        fs::remove_dir(&later)?;

        symlink(root.join("later"), saved.join("nested/missing"))?;
        assert!(!copy(&args).await?.status.success());
        assert!(saved.join("nested/missing").is_symlink());
        assert_eq!(output(copy(&refresh).await?)?.lines().count(), 2);
        assert!(!saved.join("nested/missing").is_symlink());
        assert_eq!(fs::read(root.join("later"))?, b"later");
        assert_eq!(fs::metadata(saved.join("nested/stable"))?.ino(), stable);
        assert_eq!(fs::read(saved.join("nested/child"))?, b"diff");
        assert_eq!(fs::read(saved.join("nested/missing"))?, b"add this");
        assert_eq!(fs::read(saved.join("keep"))?, b"local only");
        assert_eq!(fs::read(later)?, b"later");
        assert!(saved.join("empty").is_dir());
        assert_eq!(output(copy(&args).await?)?.lines().count(), 2);

        let exact = ["-rT", &tree_source, "project"];
        let copy = || with_input(cli(&root, "client", "cp", &exact), &host.ticket);
        output(copy().await?)?;
        output(copy().await?)?;
        assert!(root.join("project/nested").is_dir());
        assert!(!root.join("project/tree").exists());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn named_upload_batches_check_sources_and_destinations_before_refresh() -> Result<()> {
    use std::os::unix::fs::symlink;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let client = output(run(&root, "client", &["id"], "").await?)?;
        let inbox = root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let host = Publisher::serve(
            &root,
            &["--allow", &client, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let target = format!(":{}/", inbox.display());
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        fs::create_dir(root.join("tree"))?;
        fs::write(root.join("tree/original"), b"old")?;
        fs::write(root.join("tree/stable"), b"stable")?;
        let args = ["-r", "tree", "later", &target];
        let refresh = ["-r", "--refresh", "tree", "later", &target];

        let missing = copy(&args).await?;
        assert!(!missing.status.success());
        assert_eq!(missing.stdout, [] as [u8; 0]);
        assert_eq!(fs::read_dir(&inbox)?.count(), 0);
        let unreadable = root.join("later/blocked");
        fs::create_dir(root.join("later"))?;
        fs::write(&unreadable, b"unreadable")?;
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000))?;
        if geteuid().as_raw() != 0 {
            let blocked = copy(&args).await?;
            assert!(!blocked.status.success());
            assert_eq!(blocked.stdout, [] as [u8; 0]);
            assert!(!inbox.join("tree").exists());
        }
        fs::remove_file(unreadable)?;
        fs::remove_dir(root.join("later"))?;
        fs::write(root.join("later"), b"later")?;
        fs::create_dir(inbox.join("later"))?;
        let blocked = copy(&args).await?;
        assert!(!blocked.status.success());
        assert_eq!(blocked.stdout, [] as [u8; 0]);
        assert!(!inbox.join("tree").exists());
        assert!(inbox.join("later").is_dir());
        fs::remove_dir(inbox.join("later"))?;

        assert_eq!(output(copy(&args).await?)?.lines().count(), 2);
        let stable = fs::metadata(inbox.join("tree/stable"))?.ino();
        fs::write(inbox.join("tree/keep"), b"remote only")?;
        fs::write(root.join("tree/missing"), b"add this")?;
        fs::write(root.join("tree/original"), b"new")?;
        let conflict = copy(&args).await?;
        assert!(!conflict.status.success());
        assert!(String::from_utf8(conflict.stderr)?.contains("--refresh"));
        assert!(!inbox.join("tree/missing").exists());
        assert_eq!(fs::read(inbox.join("tree/original"))?, b"old");

        let replacement = format!(":{}/tree/original", inbox.display());
        assert!(
            !copy(&["--replace", "tree/original", &replacement])
                .await?
                .status
                .success()
        );
        symlink(root.join("later"), inbox.join("tree/missing"))?;
        assert!(!copy(&args).await?.status.success());
        assert!(inbox.join("tree/missing").is_symlink());
        assert_eq!(fs::read(inbox.join("tree/original"))?, b"old");
        assert_eq!(output(copy(&refresh).await?)?.lines().count(), 2);
        assert!(!inbox.join("tree/missing").is_symlink());
        assert_eq!(fs::read(root.join("later"))?, b"later");
        assert_eq!(fs::read(inbox.join("tree/original"))?, b"new");
        assert_eq!(fs::read(inbox.join("tree/missing"))?, b"add this");
        assert_eq!(fs::read(inbox.join("tree/keep"))?, b"remote only");
        assert_eq!(fs::metadata(inbox.join("tree/stable"))?.ino(), stable);
        assert_eq!(output(copy(&args).await?)?.lines().count(), 2);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn updating_a_private_file_keeps_its_returned_path() -> Result<()> {
    let (workspace, _socket) = workspace()?;
    let root = fs::canonicalize(workspace.path())?;
    let id = output(run(&root, "client", &["id"], "").await?)?;
    let other = output(run(&root, "other", &["id"], "").await?)?;
    let host = Publisher::serve(&root, &["--allow", &id, "--allow", &other]).await?;
    let copy = |device, args: &[&str]| with_input(cli(&root, device, "cp", args), &host.ticket);

    fs::write(root.join("note"), b"first")?;
    let original = output(copy("client", &["note", ":"]).await?)?;
    let separate = output(copy("other", &["note", ":"]).await?)?;
    assert_ne!(original, separate);

    fs::write(root.join("note"), b"second")?;
    let conflict = copy("client", &["note", ":"]).await?;
    assert!(!conflict.status.success());
    assert!(String::from_utf8(conflict.stderr)?.contains("--replace"));
    assert_eq!(fs::read(&original)?, b"first");
    let replace = ["--replace", "note", ":"];
    assert_eq!(output(copy("client", &replace).await?)?, original);
    assert_eq!(fs::read(&original)?, b"second");
    fs::write(root.join("note"), b"third")?;
    let refresh = ["-r", "--refresh", "note", ":"];
    assert_eq!(output(copy("client", &refresh).await?)?, original);
    assert_eq!(output(copy("client", &refresh).await?)?, original);
    assert_eq!(fs::read(&original)?, b"third");
    assert_eq!(fs::read(&separate)?, b"first");
    Ok(())
}

#[tokio::test]
async fn private_batch_cancellation_leaves_no_items_and_retry_is_scoped_to_a_device() -> Result<()>
{
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let other = output(run(&root, "other", &["id"], "").await?)?;
        let host = Publisher::serve(&root, &["--allow", &id, "--allow", &other]).await?;
        fs::write(root.join("first"), b"first")?;
        fs::write(root.join("second"), b"second")?;

        let mut command = cli(
            &root,
            "client",
            "lua",
            &[
                "-e",
                r#"
            local ok, err = pcall(kade.cp, {"first", "second"}, ":", {
                progress = function(index) return index == 1 end,
            })
            assert(not ok and string.find(tostring(err), "Copy canceled", 1, true))
        "#,
            ],
        );
        command.env("XDG_RUNTIME_DIR", &root);
        output(with_input(command, &host.ticket).await?)?;
        time::timeout(Duration::from_secs(5), async {
            loop {
                let names = fs::read_dir(&root)?.collect::<io::Result<Vec<_>>>()?;
                assert!(!names.iter().any(|entry| {
                    entry.path().join("first").is_file() || entry.path().join("second").is_file()
                }));
                if !names.iter().any(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".kade-copy-")
                }) {
                    return Ok::<_, anyhow::Error>(());
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        let copy = |identity| {
            with_input(
                cli(&root, identity, "cp", &["first", "second", ":"]),
                &host.ticket,
            )
        };
        let paths = output(copy("client").await?)?;
        let items: Vec<_> = paths.lines().collect();
        let first = items[0];
        assert_eq!(fs::read(first)?, b"first");
        assert_eq!(fs::read(items[1])?, b"second");
        let private = Path::new(first).parent().unwrap();
        assert_eq!(fs::metadata(private)?.mode() & 0o777, 0o700);
        fs::set_permissions(private, fs::Permissions::from_mode(0o755))?;
        assert!(!copy("client").await?.status.success());
        fs::set_permissions(private, fs::Permissions::from_mode(0o700))?;
        assert_eq!(output(copy("client").await?)?, paths);
        fs::write(root.join("first"), b"changed")?;
        let changed = copy("client").await?;
        assert!(!changed.status.success());
        assert_eq!(changed.stdout, [] as [u8; 0]);
        assert_eq!(fs::read(first)?, b"first");
        let separate = output(copy("other").await?)?;
        assert_ne!(separate, paths);
        assert_eq!(fs::read(separate.lines().next().unwrap())?, b"changed");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn tree_destinations_keep_the_source_name_unless_the_path_is_exact() -> Result<()> {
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
        let source = root.join("tree");
        fs::create_dir(&source)?;
        fs::write(source.join("item"), "original")?;
        let remote = format!(":{}", source.display());
        for (from, base, prefix) in [("tree", &inbox, ":"), (remote.as_str(), &root, "")] {
            let output_dir = base.join("container");
            kade_paths::private_directory(&output_dir)?;
            fs::write(output_dir.join("other"), "kept")?;
            for suffix in ["", "/"] {
                let to = format!("{prefix}{}{suffix}", output_dir.display());
                let path = output(copy(&["-r", from, &to]).await?)?;
                assert_eq!(Path::new(&path), output_dir.join("tree"));
                assert_eq!(fs::read(output_dir.join("tree/item"))?, b"original");
                assert_eq!(fs::read(output_dir.join("other"))?, b"kept");
                assert!(!output_dir.join("item").exists());
            }

            let exact = base.join("renamed");
            let to = format!("{prefix}{}", exact.display());
            for _ in 0..2 {
                let path = output(copy(&["-rT", from, &to]).await?)?;
                assert_eq!(Path::new(&path), exact);
                assert_eq!(fs::read(exact.join("item"))?, b"original");
                assert!(!exact.join("tree").exists());
            }
            let absent = format!("{prefix}{}/missing/", base.display());
            assert!(!copy(&["-r", from, &absent]).await?.status.success());
            assert!(!base.join("missing").exists());
            assert!(!copy(&["-rT", from, from, &to]).await?.status.success());
        }
        Ok(())
    })
    .await?
}
