use super::{Publisher, cli, output, run, with_input, workspace};
use anyhow::{Context as _, Result};
use iroh::{RelayMode, SecretKey};
use kade_protocol::filesystem::{CopyKey, CopyName, FileHeader, UPLOAD_SERVICE, UploadName};
use kade_transport::iroh::{address, listen};
use rustix::process::{Pid, Signal, getegid, geteuid, kill_process};
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, chown, symlink};
use std::path::Path;
use std::process::Output;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tokio::time;

fn failure(result: Output) -> Result<String> {
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    Ok(String::from_utf8(result.stderr)?)
}

#[tokio::test]
async fn copy_signals_preserve_an_unconfirmed_upload() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        fs::write(root.join("file"), b"data")?;
        let publisher = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
        let ticket = address::ticket(&publisher.addr())?;
        let name = UploadName::File(
            CopyName::parse("file")?,
            Some(FileHeader::try_new(0o600, 0)?),
        );
        let mut prefix = vec![0; 3 + size_of::<CopyKey>() + name.prefix(4)?.len()];

        for (signal, status) in [(Signal::INT, 130), (Signal::TERM, 143)] {
            let mut child = cli(&root, "client", "cp", &["file", ":"]).spawn()?;
            let mut input = child.stdin.take().context("Missing copy input pipe")?;
            input.write_all(ticket.as_bytes()).await?;
            drop(input);

            let connection = publisher
                .accept()
                .await
                .context("Missing upload connection")?
                .await?;
            let (mut send, mut recv) = connection.accept_bi().await?;
            let mut service = [0];
            recv.read_exact(&mut service).await?;
            assert_eq!(service, [UPLOAD_SERVICE]);
            send.write_all(&[0]).await?;
            recv.read_exact(&mut prefix).await?;
            send.write_all(&[0]).await?;
            let mut data = [0; 4];
            recv.read_exact(&mut data).await?;
            assert_eq!(&data, b"data");
            send.write_all(&[0]).await?;
            assert_eq!(recv.read_to_end(0).await?, [0u8; 0]);

            let pid = child.id().context("Copy exited before the receipt")?;
            kill_process(Pid::from_raw(i32::try_from(pid)?).unwrap(), signal)?;
            let result = child.wait_with_output().await?;
            assert_eq!(result.status.code(), Some(status), "{result:?}");
            let stderr = failure(result)?;
            assert!(
                stderr.contains("The destination may have changed"),
                "{stderr}"
            );
            assert!(stderr.contains("Upload canceled"), "{stderr}");
        }
        publisher.close().await;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_recursive_copy_uses_the_measured_names_and_file_lengths() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path().canonicalize()?;
        let inbox = root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(
            &root,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let contents = vec![7; 512 * 1024];
        for (from, to) in [("project", ":~/inbox/"), (":~/project", "inbox/")] {
            let project = root.join("project");
            let saved = inbox.join("project");
            for index in 1..=12 {
                let part = project.join(index.to_string());
                fs::create_dir_all(&part)?;
                fs::write(part.join("log"), &contents)?;
            }
            let script = format!(
                r#"
                local changed = false
                kade.cp("{from}", "{to}", {{
                    recursive = true,
                    progress = function(_, done, total)
                        if changed or done == 0 or done == total then return end
                        changed = true
                        for i = 1, 12 do
                            local dir = "project/" .. i
                            assert(io.open(dir .. "/log", "ab")):write("later"):close()
                            assert(io.open(dir .. "/new", "wb")):write("new"):close()
                        end
                    end,
                }})
                assert(changed)
                "#
            );
            let mut command = cli(&root, "client", "lua", &["-e", &script]);
            command
                .env_remove("KADE_SOCKET")
                .env("XDG_RUNTIME_DIR", &root);
            output(with_input(command, &host.ticket).await?)?;
            for index in 1..=12 {
                let part = index.to_string();
                assert!(project.join(&part).join("new").exists());
                assert!(!saved.join(&part).join("new").exists());
                assert_eq!(fs::read(saved.join(part).join("log"))?, contents);
            }
            fs::remove_dir_all(project)?;
            fs::remove_dir_all(saved)?;
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_names_nested_merge_failures_once_in_both_directions() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (host_dir, _socket) = workspace()?;
        let (client_dir, _socket) = workspace()?;
        let host_root = fs::canonicalize(host_dir.path())?;
        let client_root = fs::canonicalize(client_dir.path())?;
        let inbox = host_root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let id = output(run(&client_root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(
            &host_root,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy =
            |args: &[&str]| with_input(cli(&client_root, "client", "cp", args), &host.ticket);

        fs::create_dir(client_root.join("download"))?;
        let remote_tree = format!(":{}/tree", host_root.display());
        let remote_inbox = format!(":{}/", inbox.display());
        for (source, saved, args) in [
            (
                client_root.join("tree/nested"),
                inbox.join("tree/nested"),
                ["-r", "tree", &remote_inbox],
            ),
            (
                host_root.join("tree/nested"),
                client_root.join("download/tree/nested"),
                ["-r", &remote_tree, "download/"],
            ),
        ] {
            fs::create_dir_all(&source)?;
            for name in ["entry", "left", "right"] {
                fs::write(source.join(name), b"old")?;
            }
            symlink("left", source.join("link"))?;
            let receipt = output(copy(&args).await?)?;
            let contents = "The destination contents differ";
            let access = "The destination must belong to this account";
            let check = |report: &str, entry: &str, cause: &str| {
                assert!(report.contains(entry), "{report}");
                assert_eq!(report.matches(cause).count(), 1, "{report}");
                assert!(!report.contains(host_root.to_str().unwrap()), "{report}");
                assert!(!report.contains(".kade-copy-"), "{report}");
                assert!(!report.contains("partly updated"), "{report}");
            };
            let refresh = ["-r", "--refresh", args[1], args[2]];

            fs::write(source.join("entry"), b"new")?;
            let report = failure(copy(&args).await?)?;
            check(&report, "nested/entry", contents);
            assert_eq!(fs::read(saved.join("entry"))?, b"old");

            for (target, entry, private) in [
                (saved.join("entry"), "nested/entry", 0o600),
                (saved.clone(), "Folder entry \"nested\"", 0o700),
            ] {
                chown(&target, None, Some(getegid().as_raw()))?;
                for (write, cause) in [
                    (0o020, "This destination permits group writes"),
                    (0o022, access),
                ] {
                    fs::set_permissions(&target, Permissions::from_mode(private | write))?;
                    let report = failure(copy(&refresh).await?)?;
                    check(&report, entry, cause);
                }
                fs::set_permissions(&target, Permissions::from_mode(private))?;
            }
            assert_eq!(output(copy(&refresh).await?)?, receipt);
            assert_eq!(fs::read(saved.join("entry"))?, b"new");

            fs::create_dir(source.join("type"))?;
            fs::write(saved.join("type"), b"file")?;
            let report = failure(copy(&refresh).await?)?;
            check(&report, "nested/type", contents);
            assert_eq!(fs::read(saved.join("type"))?, b"file");
            fs::remove_file(saved.join("type"))?;

            fs::remove_file(source.join("link"))?;
            symlink("right", source.join("link"))?;
            let report = failure(copy(&args).await?)?;
            check(&report, "nested/link", contents);
            assert_eq!(fs::read_link(saved.join("link"))?, Path::new("left"));
            assert_eq!(output(copy(&refresh).await?)?, receipt);
            assert_eq!(fs::read_link(saved.join("link"))?, Path::new("right"));

            fs::remove_file(source.join("entry"))?;
            symlink("left", source.join("entry"))?;
            fs::remove_file(source.join("link"))?;
            fs::write(source.join("link"), b"regular")?;
            fs::create_dir(source.join("blocked"))?;
            fs::write(saved.join("blocked"), b"local")?;
            let report = failure(copy(&refresh).await?)?;
            check(&report, "nested/blocked", contents);
            assert_eq!(fs::read(saved.join("entry"))?, b"new");
            assert_eq!(fs::read_link(saved.join("link"))?, Path::new("right"));

            fs::remove_file(saved.join("blocked"))?;
            assert_eq!(output(copy(&refresh).await?)?, receipt);
            assert_eq!(fs::read_link(saved.join("entry"))?, Path::new("left"));
            assert_eq!(fs::read(saved.join("link"))?, b"regular");
            assert_eq!(fs::read(saved.join("right"))?, b"old");
            assert_eq!(output(copy(&refresh).await?)?, receipt);
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_publication_reports_partial_writes_and_retries() -> Result<()> {
    if geteuid().as_raw() == 0 {
        return Ok(());
    }
    time::timeout(Duration::from_secs(45), async {
        let (host_dir, _socket) = workspace()?;
        let (client_dir, _socket) = workspace()?;
        let host_root = fs::canonicalize(host_dir.path())?;
        let client_root = fs::canonicalize(client_dir.path())?;
        let inbox = host_root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let id = output(run(&client_root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(
            &host_root,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy =
            |args: &[&str]| with_input(cli(&client_root, "client", "cp", args), &host.ticket);

        kade_paths::private_directory(&client_root.join("download"))?;
        let remote_inbox = format!(":{}/", inbox.display());
        let remote_first = format!(":{}/first", host_root.display());
        let remote_tree = format!(":{}/tree", host_root.display());
        for (root, args, blocked_name, entry) in [
            (
                &client_root,
                ["first", "tree", remote_inbox.as_str()],
                "file\nname",
                "\"tree/blocked/file\\nname\"",
            ),
            (
                &client_root,
                ["first", "tree", ":"],
                "file",
                "tree/blocked/file",
            ),
            (
                &host_root,
                [remote_first.as_str(), remote_tree.as_str(), "download/"],
                "file",
                "tree/blocked/file",
            ),
        ] {
            let args = ["-r", "--refresh", args[0], args[1], args[2]];
            let source_first = root.join("first");
            let source_tree = root.join("tree");
            fs::create_dir_all(source_tree.join("blocked"))?;
            fs::write(&source_first, b"old")?;
            fs::write(source_tree.join("aaa"), b"old")?;
            let source_file = source_tree.join("blocked").join(blocked_name);
            fs::write(&source_file, b"old")?;

            let receipt = output(copy(&args).await?)?;
            let paths: Vec<_> = receipt.lines().map(Path::new).collect();
            let [first, tree] = paths.as_slice() else {
                anyhow::bail!("Expected two receipts. Got {receipt}");
            };
            fs::write(&source_first, b"new")?;
            fs::write(source_tree.join("aaa"), b"new")?;
            fs::write(&source_file, b"new")?;
            let blocked = tree.join("blocked");
            let blocked_file = blocked.join(blocked_name);
            fs::set_permissions(&blocked, Permissions::from_mode(0o500))?;

            let partial = copy(&args).await;
            let first_after_failure = fs::read(first);
            let tree_after_failure = fs::read(tree.join("aaa"));
            let blocked_after_failure = fs::read(&blocked_file);
            let unchanged = copy(&args).await;
            fs::set_permissions(&blocked, Permissions::from_mode(0o700))?;

            let partial = failure(partial?)?;
            let count = match tree_after_failure?.as_slice() {
                b"old" => "1 entry was already published",
                b"new" => "2 entries were already published",
                bytes => anyhow::bail!("Unexpected destination contents {bytes:?}"),
            };
            assert!(partial.contains(entry), "{partial}");
            assert!(partial.contains(count), "{partial}");
            assert_eq!(partial.matches("Permission denied").count(), 1, "{partial}");
            assert!(!partial.contains(host_root.to_str().unwrap()), "{partial}");
            assert!(!partial.contains(".kade-copy-"), "{partial}");
            assert_eq!(first_after_failure?, b"new");
            assert_eq!(blocked_after_failure?, b"old");

            let unchanged = failure(unchanged?)?;
            assert!(unchanged.contains(entry), "{unchanged}");
            assert!(!unchanged.contains("partly updated"), "{unchanged}");
            assert_eq!(
                unchanged.matches("Permission denied").count(),
                1,
                "{unchanged}"
            );
            assert_eq!(output(copy(&args).await?)?, receipt);
            assert_eq!(fs::read(tree.join("aaa"))?, b"new");
            assert_eq!(fs::read(blocked_file)?, b"new");
            assert_eq!(output(copy(&args).await?)?, receipt);
            fs::remove_file(source_file)?;
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_publication_names_the_unreadable_source_entry() -> Result<()> {
    if geteuid().as_raw() == 0 {
        return Ok(());
    }

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(&root, &["--allow", &id]).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let input = root.join("project/sub/entry");
        fs::create_dir_all(input.parent().unwrap())?;
        fs::write(&input, b"input")?;
        let remote = format!(":{}/project", root.display());

        fs::set_permissions(&input, Permissions::from_mode(0o000))?;
        for args in [["-r", "project", ":"], ["-r", &remote, "received"]] {
            let error = failure(copy(&args).await?)?;
            assert!(error.contains("sub/entry"), "{error}");
            assert_eq!(error.matches("Permission denied").count(), 1, "{error}");
        }
        assert!(!root.join("received").exists());
        Ok(())
    })
    .await?
}
