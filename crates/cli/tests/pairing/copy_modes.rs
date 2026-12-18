use super::{Publisher, cli, output, run, with_input, workspace};
use anyhow::Result;
use kade_transport::iroh::address;
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;
use tokio::time;

const FIRST: Duration = Duration::new(1_700_000_000, 123_456_789);

fn set_attributes(path: &Path, mode: u32, date: SystemTime) -> Result<()> {
    let file = File::open(path)?;
    file.set_modified(date)?;
    file.set_permissions(Permissions::from_mode(mode))?;
    Ok(())
}

fn check_attributes(path: &Path, mode: u32, date: SystemTime) -> Result<()> {
    let metadata = fs::metadata(path)?;
    assert_eq!(metadata.mode() & 0o7777, mode, "{}", path.display());
    assert_eq!(metadata.modified()?, date, "{}", path.display());
    Ok(())
}

#[tokio::test]
async fn copy_modes_regular_upload_and_download_keep_identical_existing_files() -> Result<()> {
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
        let source = root.join("script");
        let saved = inbox.join("script");
        let target = format!(":{}", saved.display());
        let local = root.join("download");
        let date = UNIX_EPOCH + FIRST;
        fs::write(&source, b"contents")?;
        set_attributes(&source, 0o7750, date)?;

        output(copy(&["--preserve-mode", "script", &target]).await?)?;
        check_attributes(&saved, 0o750, date)?;
        output(copy(&["--preserve-mode", &target, "download"]).await?)?;
        check_attributes(&local, 0o750, date)?;

        for (existing, args) in [
            (&saved, ["script", target.as_str()]),
            (&local, [target.as_str(), "download"]),
        ] {
            let old_date = date - Duration::from_secs(1);
            set_attributes(existing, 0o644, old_date)?;
            let sibling = existing.with_extension("sibling");
            fs::hard_link(existing, &sibling)?;
            let inode = fs::metadata(existing)?.ino();
            output(copy(&args).await?)?;
            check_attributes(existing, 0o644, old_date)?;
            assert_eq!(fs::metadata(existing)?.ino(), inode);
            assert_eq!(fs::read(existing)?, b"contents");
        }

        fs::write(&source, b"different")?;
        assert!(
            !copy(&["--preserve-mode", "script", &target])
                .await?
                .status
                .success()
        );
        assert_eq!(fs::read(&saved)?, b"contents");
        assert_eq!(fs::metadata(&saved)?.mode() & 0o7777, 0o644);

        set_attributes(&source, 0o770, date)?;
        let keyed = output(copy(&["--preserve-mode", "script", ":"]).await?)?;
        assert_eq!(fs::metadata(&keyed)?.mode() & 0o7777, 0o770);
        assert_eq!(output(copy(&["script", ":"]).await?)?, keyed);
        assert_eq!(fs::metadata(&keyed)?.mode() & 0o7777, 0o770);

        set_attributes(&source, 0o640, date)?;
        output(copy(&["--replace", "--preserve-mode", "script", &target]).await?)?;
        check_attributes(&saved, 0o640, date)?;
        assert_eq!(fs::read(&saved)?, b"different");
        output(copy(&["--replace", "--preserve-mode", &target, "download"]).await?)?;
        check_attributes(&local, 0o640, date)?;
        assert_eq!(fs::read(&local)?, b"different");
        for path in [&saved, &local] {
            let sibling = path.with_extension("sibling");
            check_attributes(&sibling, 0o644, date - Duration::from_secs(1))?;
            assert_eq!(fs::read(&sibling)?, b"contents");
            assert_ne!(fs::metadata(&sibling)?.ino(), fs::metadata(path)?.ino());
        }
        Ok(())
    })
    .await?
}

async fn serve_relay(root: &Path, origin: &Path, target: &Path) -> Result<[Publisher; 2]> {
    let id = output(run(root, "client", &["id"], "").await?)?;
    let inbox = target.join("inbox");
    kade_paths::private_directory(&inbox)?;
    let from = Publisher::serve(origin, &["--allow", &id]).await?;
    let to = Publisher::serve(
        target,
        &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
    )
    .await?;
    let hosts = root.join("kade/hosts");
    kade_paths::private_directory(&hosts)?;
    for (host, label) in [(&from, "origin"), (&to, "target")] {
        let key = address::public_id(&host.ticket)?;
        kade_paths::install_private(
            &hosts.join(format!("{key}.host")),
            format!("{}\n{label}", host.ticket).as_bytes(),
        )?;
    }
    Ok([from, to])
}

fn check_copied_tree(tree: &Path) -> Result<()> {
    assert!(fs::symlink_metadata(tree)?.is_dir());
    assert_eq!(fs::read_link(tree.join("sub/link"))?, Path::new("../file"));
    assert_eq!(fs::read_link(tree.join("directory"))?, Path::new("sub"));
    assert_eq!(
        fs::read_link(tree.join("chain"))?.as_os_str(),
        OsStr::new("./directory/link")
    );
    assert_eq!(fs::read(tree.join("chain"))?, b"contents");
    assert!(!tree.join("pipe").exists());
    assert!(!tree.join("socket").exists());
    Ok(())
}

async fn check_rejected_sources(root: &Path, origin: &Path, destination: &str) -> Result<()> {
    let copy = |args: &[&str]| with_input(cli(root, "client", "cp", args), "");
    let pipe = origin.join("tree/pipe");
    assert!(
        Command::new("mkfifo")
            .arg(root.join("pipe"))
            .status()
            .await?
            .success()
    );
    symlink("pipe", root.join("pipe-alias"))?;
    symlink("missing", root.join("dangling"))?;
    symlink("missing", origin.join("dangling"))?;
    let remote_pipe = format!("origin:{}", pipe.display());
    let remote_dangling = format!("origin:{}/dangling", origin.display());
    for (source, target) in [
        ("pipe", destination),
        ("pipe-alias", destination),
        ("dangling", destination),
        (remote_pipe.as_str(), "rejected"),
        (remote_dangling.as_str(), "rejected"),
    ] {
        let result = time::timeout(Duration::from_secs(5), copy(&[source, target])).await??;
        assert!(!result.status.success(), "{source}");
    }
    assert!(!root.join("rejected").exists());
    Ok(())
}

#[tokio::test]
async fn copy_modes_recursive_relay_and_refresh_keep_grant_and_conflict_checks() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (desk, _socket) = workspace()?;
        let (origin, _origin_socket) = workspace()?;
        let (target, _target_socket) = workspace()?;
        let root = fs::canonicalize(desk.path())?;
        let origin = fs::canonicalize(origin.path())?;
        let target = fs::canonicalize(target.path())?;
        let inbox = target.join("inbox");
        let _publishers = serve_relay(&root, &origin, &target).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), "");
        let date = UNIX_EPOCH - Duration::from_nanos(123_456_789);
        let later = UNIX_EPOCH + FIRST;
        let tree = origin.join("tree");
        let source = tree.join("nested/run");
        fs::create_dir_all(tree.join("nested"))?;
        set_attributes(&tree.join("nested"), 0o750, date)?;
        fs::write(&source, b"script")?;
        set_attributes(&source, 0o750, date)?;

        let remote = format!("origin:{}", tree.display());
        let not_granted = format!("target:{}/other", target.display());
        assert!(
            !copy(&["-r", "--preserve-mode", &remote, &not_granted])
                .await?
                .status
                .success()
        );
        let granted = format!("target:{}/", inbox.display());
        let relay = ["-r", "--preserve-mode", &remote, &granted];
        output(copy(&relay).await?)?;
        let saved = inbox.join("tree/nested/run");
        check_attributes(&saved, 0o750, date)?;
        assert_eq!(fs::metadata(saved.parent().unwrap())?.mode() & 0o777, 0o750);

        let received = format!("target:{}/tree", inbox.display());
        output(copy(&["-r", "--preserve-mode", &received, "received"]).await?)?;
        let local = root.join("received/nested/run");
        check_attributes(&local, 0o750, date)?;
        let uploaded = root.join("upload");
        fs::create_dir(&uploaded)?;
        fs::write(uploaded.join("run"), b"local")?;
        set_attributes(&uploaded.join("run"), 0o751, later)?;
        output(copy(&["-r", "--preserve-mode", "upload", &granted]).await?)?;
        check_attributes(&inbox.join("upload/run"), 0o751, later)?;

        set_attributes(&source, 0o754, date)?;
        output(copy(&relay).await?)?;
        check_attributes(&saved, 0o750, date)?;
        let default_refresh = ["-r", "--refresh", &remote, &granted];
        let inode = fs::metadata(&saved)?.ino();
        output(copy(&default_refresh).await?)?;
        check_attributes(&saved, 0o750, date)?;
        assert_eq!(fs::metadata(&saved)?.ino(), inode);

        let refresh = ["-r", "--refresh", "--preserve-mode", &remote, &granted];
        set_attributes(&saved, 0o770, date)?;
        assert!(!copy(&refresh).await?.status.success());
        check_attributes(&saved, 0o770, date)?;
        set_attributes(&saved, 0o750, date)?;
        output(copy(&refresh).await?)?;
        check_attributes(&saved, 0o754, date)?;
        set_attributes(&source, 0o754, later)?;
        output(copy(&refresh).await?)?;
        check_attributes(&saved, 0o754, later)?;
        let inode = fs::metadata(&saved)?.ino();
        output(copy(&refresh).await?)?;
        assert_eq!(fs::metadata(&saved)?.ino(), inode);

        fs::write(&source, b"change")?;
        assert!(!copy(&relay).await?.status.success());
        assert_eq!(fs::read(&saved)?, b"script");
        let sibling = inbox.join("also-linked");
        fs::hard_link(&saved, &sibling)?;
        output(copy(&refresh).await?)?;
        assert_eq!(fs::read(&saved)?, b"change");
        assert_eq!(fs::read(&sibling)?, b"script");
        check_attributes(&sibling, 0o754, later)?;
        Ok(())
    })
    .await?
}
