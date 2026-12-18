use super::{Publisher, cli, output, run, with_input, workspace};
use anyhow::Result;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time;

#[tokio::test]
async fn restart_removes_an_interrupted_batch_below_a_temporary_tree_grant() -> Result<()> {
    let (workspace, _socket) = workspace()?;
    check_interrupted_batch(fs::canonicalize(workspace.path())?).await
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "mounts private disk images with hdiutil"]
async fn restart_removes_interrupted_uploads_on_macos_volumes() -> Result<()> {
    use tokio::process::Command;

    for format in ["ExFAT", "MS-DOS FAT32", "APFS", "HFS+"] {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let image = root.join("upload.sparseimage");
        let mount = root.join("project");
        fs::create_dir(&mount)?;
        output(
            Command::new("/usr/bin/hdiutil")
                .args(["create", "-type", "SPARSE", "-size", "128m", "-fs", format])
                .args(["-volname", "KadeUpload"])
                .arg(&image)
                .output()
                .await?,
        )?;
        output(
            Command::new("/usr/bin/hdiutil")
                .args(["attach", "-nobrowse", "-owners", "off", "-mountpoint"])
                .arg(&mount)
                .arg(image)
                .output()
                .await?,
        )?;

        let result = tokio::spawn(check_interrupted_batch(root)).await;
        output(
            Command::new("/usr/bin/hdiutil")
                .arg("detach")
                .arg(mount)
                .output()
                .await?,
        )?;
        result??;
    }
    Ok(())
}

async fn check_interrupted_batch(root: PathBuf) -> Result<()> {
    use std::collections::BTreeSet;
    use std::io;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    time::timeout(Duration::from_secs(30), async {
        let client = output(run(&root, "client", &["id"], "").await?)?;
        let grant = root.join("project");
        let nested = grant.join("build/output");
        fs::create_dir_all(&nested)?;
        fs::write(nested.join("keep"), b"original")?;
        let names = || {
            fs::read_dir(&nested)?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<io::Result<BTreeSet<_>>>()
        };
        let original = names()?;
        fs::write(root.join("first"), b"first")?;
        fs::write(root.join("second"), b"second")?;

        let mut host = Publisher::serve(
            &root,
            &["--allow", &client, "--write-tree", grant.to_str().unwrap()],
        )
        .await?;
        let script = r#"
            kade.cp({"first", "second"}, ":~/project/build/output/", {
                progress = function(index)
                    if index == 2 then
                        print("first received")
                        io.flush()
                        io.read()
                    end
                end,
            })
        "#;
        let mut upload = cli(&root, "client", "lua", &["-e", script])
            .env_remove("KADE_SOCKET")
            .env("XDG_RUNTIME_DIR", &root)
            .spawn()?;
        let ticket = format!("{}\n", host.ticket);
        upload
            .stdin
            .as_mut()
            .unwrap()
            .write_all(ticket.as_bytes())
            .await?;
        let mut progress = BufReader::new(upload.stdout.take().unwrap()).lines();
        let Some(message) = progress.next_line().await? else {
            let result = upload.wait_with_output().await?;
            anyhow::bail!(
                "The upload stopped before item two ({}): {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            );
        };
        assert_eq!(message, "first received");
        host.child.kill().await?;
        upload.kill().await?;
        assert!(names()?.len() > original.len());

        let restarted = Publisher::serve(&root, &["--allow", &client]).await?;
        output(run(&root, "client", super::HOSTS, &restarted.ticket).await?)?;
        assert_eq!(fs::read(nested.join("keep"))?, b"original");
        assert_eq!(names()?, original);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn an_unavailable_write_directory_does_not_block_other_grants_and_recovers() -> Result<()> {
    use rustix::process::getegid;
    use std::os::unix::fs::{PermissionsExt as _, chown};

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let project = root.join("project");
        let build = project.join("build");
        let shared = project.join("shared");
        fs::create_dir_all(&shared)?;
        chown(&shared, None, Some(getegid().as_raw()))?;
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o775))?;
        fs::write(root.join("input"), b"one")?;
        let mut host = Publisher::serve(
            &root,
            &[
                "--allow",
                &id,
                "--write-group-tree",
                project.to_str().unwrap(),
                "--write-dir",
                build.to_str().unwrap(),
                "--write-dir",
                shared.to_str().unwrap(),
            ],
        )
        .await?;
        for location in [&build, &shared] {
            let warning = host.message().await?;
            assert!(warning.contains(location.to_str().unwrap()), "{warning}");
            if location == &shared {
                assert!(warning.contains("--write-group-tree"), "{warning}");
                assert!(!warning.contains("--group-writable"), "{warning}");
            }
        }
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let target = |name| format!(":{}/{name}/", project.display());
        let build_target = target("build");
        let shared_target = target("shared");
        for unavailable in [&build_target, &shared_target] {
            let error = copy(&["input", unavailable]).await?;
            assert!(!error.status.success());
            let message = String::from_utf8(error.stderr)?;
            assert!(message.contains("unavailable"), "{message}");
            if unavailable == &shared_target {
                assert!(message.contains("--write-group-tree"), "{message}");
                assert!(!message.contains("--group-writable"), "{message}");
            }
            assert!(!message.contains(project.to_str().unwrap()), "{message}");
        }
        assert!(!shared.join("input").exists());
        let good = format!(":{}/", project.display());
        output(copy(&["input", &good]).await?)?;
        assert_eq!(fs::read(project.join("input"))?, b"one");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755))?;
        output(copy(&["input", &shared_target]).await?)?;
        assert_eq!(fs::read(shared.join("input"))?, b"one");
        for data in ["one", "two"] {
            fs::create_dir(&build)?;
            fs::write(root.join("input"), data)?;
            output(copy(&["input", &build_target]).await?)?;
            assert_eq!(fs::read_to_string(build.join("input"))?, data);
            fs::remove_dir_all(&build)?;
        }
        Ok(())
    })
    .await?
}
