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

#[cfg(target_os = "macos")]
#[tokio::test]
async fn replace_in_downloads_keeps_the_directory_restriction() -> Result<()> {
    use std::process::Command;

    fn restrict(path: &Path, rule: &str) -> Result<()> {
        output(
            Command::new("/bin/chmod")
                .args(["+a", rule])
                .arg(path)
                .output()?,
        )?;
        Ok(())
    }

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let downloads = root.join("Downloads");
        fs::create_dir(&downloads)?;
        restrict(&downloads, "everyone deny delete")?;
        let destination = downloads.join("report");
        let source = root.join("report");
        fs::write(&source, b"new")?;
        fs::write(&destination, b"old")?;
        let host = Publisher::serve(&root, &["--allow", &id]).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let remote = format!(":{}", source.display());
        let request = ["--replace", &remote, "Downloads/"];
        output(copy(&request).await?)?;
        assert_eq!(fs::read(&destination)?, b"new");
        let rules = output(
            Command::new("/bin/ls")
                .arg("-lde")
                .arg(&downloads)
                .output()?,
        )?;
        assert!(rules.contains("deny delete"), "{rules}");
        fs::write(&source, b"later")?;
        restrict(&destination, "everyone deny delete")?;
        assert!(!copy(&request).await?.status.success());
        assert_eq!(fs::read(&destination)?, b"new");
        output(
            Command::new("/bin/chmod")
                .arg("-N")
                .arg(&destination)
                .output()?,
        )?;
        restrict(&downloads, "everyone allow add_file")?;
        assert!(!copy(&request).await?.status.success());
        assert_eq!(fs::read(&destination)?, b"new");
        output(
            Command::new("/bin/chmod")
                .arg("-N")
                .arg(&downloads)
                .output()?,
        )?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_write_tree_checks_each_owned_directory_and_honors_a_narrower_grant() -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let project = root.join("checkout");
        let nested = project.join("build/outputs");
        let local_only = project.join("restricted");
        fs::create_dir_all(&nested)?;
        fs::create_dir_all(local_only.join("build/cache"))?;
        fs::create_dir(root.join("other"))?;
        fs::write(root.join("input"), b"first")?;
        symlink(root.join("other"), project.join("link"))?;
        let target = |relative: &str| format!(":{}/{relative}", project.display());
        let file = target("build/outputs/one");
        let mut host = Publisher::serve(
            &root,
            &["--allow", &id, "--write-dir", project.to_str().unwrap()],
        )
        .await?;
        let error = with_input(cli(&root, "client", "cp", &["input", &file]), &host.ticket).await?;
        assert!(!error.status.success());
        assert!(String::from_utf8(error.stderr)?.contains("--write-tree"));
        host.child.kill().await?;

        let host = Publisher::serve(
            &root,
            &[
                "--allow",
                &id,
                "--write-tree",
                project.to_str().unwrap(),
                "--write-dir",
                local_only.to_str().unwrap(),
            ],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        output(copy(&["input", &file]).await?)?;
        output(copy(&["input", &file]).await?)?;
        assert_eq!(fs::read(nested.join("one"))?, b"first");
        fs::write(root.join("input"), b"later")?;
        let differs = copy(&["input", &file]).await?;
        assert!(!differs.status.success());
        assert!(String::from_utf8(differs.stderr)?.contains("--replace"));
        output(copy(&["--replace", "input", &file]).await?)?;
        assert_eq!(fs::read(nested.join("one"))?, b"later");
        output(copy(&["input", &target("build/outputs/")]).await?)?;
        assert_eq!(fs::read(nested.join("input"))?, b"later");
        for relative in ["restricted/build/cache/one", "link/one"] {
            assert!(!copy(&["input", &target(relative)]).await?.status.success());
        }
        for relative in ["missing/one", "missing/"] {
            let absent = copy(&["input", &target(relative)]).await?;
            assert!(!absent.status.success());
            let message = String::from_utf8(absent.stderr)?;
            assert!(message.contains("existing directory"), "{message}");
            assert!(!message.contains("--write-dir"), "{message}");
        }
        assert!(!local_only.join("build/cache/one").exists());
        assert!(!root.join("other/one").exists());
        fs::set_permissions(project.join("build"), fs::Permissions::from_mode(0o775))?;
        assert!(
            !copy(&["input", &target("build/outputs/another")])
                .await?
                .status
                .success()
        );
        assert!(!nested.join("another").exists());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn group_permissions_need_approval_from_the_receiver() -> Result<()> {
    use rustix::process::{getegid, getgroups};
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, chown};

    time::timeout(Duration::from_secs(60), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let checkout = root.join("project");
        let source = root.join("fresh");
        let target = checkout.join("file");
        fs::create_dir(&checkout)?;
        fs::create_dir(&source)?;
        fs::write(&target, b"original")?;
        fs::write(source.join("file"), b"updated")?;
        for path in [&checkout, &target] {
            chown(path, None, Some(getegid().as_raw()))?;
        }
        fs::set_permissions(&target, fs::Permissions::from_mode(0o664))?;
        fs::set_permissions(&checkout, fs::Permissions::from_mode(0o775))?;
        let host = Publisher::serve(
            &root,
            &[
                "--allow",
                &id,
                "--write-group-tree",
                checkout.to_str().unwrap(),
            ],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let remote = format!(":{}", source.display());
        let error = copy(&["-rT", "--refresh", &remote, "project"]).await?;
        assert!(!error.status.success());
        assert!(String::from_utf8(error.stderr)?.contains("--group-writable"));
        assert_eq!(fs::read(&target)?, b"original");
        let approved = ["-rT", "--refresh", "--group-writable", &remote, "project"];
        output(copy(&approved).await?)?;
        let inode = target.metadata()?.ino();
        output(copy(&approved).await?)?;
        assert_eq!(target.metadata()?.ino(), inode);
        assert_eq!(fs::read(&target)?, b"updated");
        assert_eq!(target.metadata()?.mode() & 0o777, 0o664);
        fs::write(source.join("file"), b"uploaded")?;
        let path = format!(":{}/file", checkout.display());
        assert!(
            !copy(&["--group-writable", "--replace", "fresh/file", &path])
                .await?
                .status
                .success()
        );
        output(copy(&["--replace", "fresh/file", &path]).await?)?;
        assert_eq!(fs::read(&target)?, b"uploaded");
        assert_eq!(target.metadata()?.mode() & 0o777, 0o664);
        assert_eq!(checkout.metadata()?.mode() & 0o777, 0o775);
        if let Some(group) = getgroups()?
            .into_iter()
            .find(|gid| *gid != getegid() && gid.as_raw() != 0)
        {
            for entry in [&checkout, &target] {
                chown(entry, None, Some(group.as_raw()))?;
            }
            fs::write(source.join("file"), b"group")?;
            output(copy(&approved).await?)?;
            assert_eq!(target.metadata()?.gid(), group.as_raw());
            assert_eq!(fs::read(&target)?, b"group");
            fs::write(source.join("file"), b"uploaded")?;
            output(copy(&["--replace", "fresh/file", &path]).await?)?;
            assert_eq!(target.metadata()?.gid(), group.as_raw());
        }
        fs::set_permissions(&target, fs::Permissions::from_mode(0o666))?;
        fs::write(source.join("file"), b"world")?;
        assert!(!copy(&approved).await?.status.success());
        assert!(
            !copy(&["--replace", "fresh/file", &path])
                .await?
                .status
                .success()
        );
        assert_eq!(fs::read(&target)?, b"uploaded");
        Ok(())
    })
    .await?
}
