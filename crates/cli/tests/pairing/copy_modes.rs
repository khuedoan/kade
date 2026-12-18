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

#[tokio::test]
async fn recursive_copy_follows_source_aliases_and_preserves_internal_links() -> Result<()> {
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
        let tree = origin.join("tree");
        fs::create_dir_all(tree.join("sub"))?;
        fs::write(tree.join("file"), b"contents")?;
        symlink("../file", tree.join("sub/link"))?;
        symlink("sub", tree.join("directory"))?;
        symlink("./directory/link", tree.join("chain"))?;
        symlink("tree", origin.join("project"))?;
        symlink("tree/file", origin.join("report"))?;
        let pipe = tree.join("pipe");
        assert!(Command::new("mkfifo").arg(&pipe).status().await?.success());
        let _socket = UnixListener::bind(tree.join("socket"))?;

        let remote = format!("origin:{}/project", origin.display());
        let destination = format!("target:{}/", inbox.display());
        assert!(!copy(&[&remote, &destination]).await?.status.success());
        let relay = ["-r", &remote, &destination];
        output(copy(&relay).await?)?;
        let saved = inbox.join("project");
        let inode = fs::symlink_metadata(saved.join("sub/link"))?.ino();
        symlink("file", tree.join("added"))?;
        output(copy(&relay).await?)?;
        assert_eq!(fs::symlink_metadata(saved.join("sub/link"))?.ino(), inode);
        assert_eq!(fs::read_link(saved.join("added"))?, Path::new("file"));

        output(copy(&["-r", &remote, "."]).await?)?;
        let local = root.join("project");
        symlink("project", root.join("upload"))?;
        let upload = ["-r", "upload", "target:"];
        let keyed = output(copy(&upload).await?)?;
        assert_eq!(output(copy(&upload).await?)?, keyed);
        output(copy(&["-r", "upload", &destination]).await?)?;
        for tree in [&saved, &local, &inbox.join("upload"), Path::new(&keyed)] {
            check_copied_tree(tree)?;
        }

        let report = format!("origin:{}/report", origin.display());
        output(copy(&[&report, "."]).await?)?;
        output(copy(&[&report, &destination]).await?)?;
        symlink("report", root.join("report-upload"))?;
        output(copy(&["report-upload", &destination]).await?)?;
        for file in [
            root.join("report"),
            inbox.join("report"),
            inbox.join("report-upload"),
        ] {
            let metadata = fs::symlink_metadata(&file)?;
            assert!(metadata.is_file());
            assert_eq!(metadata.mode() & 0o777, 0o600);
            assert_eq!(fs::read(file)?, b"contents");
        }

        check_rejected_sources(&root, &origin, &destination).await?;
        assert_eq!(fs::read_dir(&inbox)?.count(), 4);

        symlink("pipe", tree.join("omitted"))?;
        output(copy(&relay).await?)?;
        assert_eq!(fs::read_link(saved.join("omitted"))?, Path::new("pipe"));
        assert!(!saved.join("pipe").exists());

        let named = format!("target:{}", saved.display());
        fs::write(root.join("outside"), b"outside")?;
        symlink("../outside", local.join("escape"))?;
        assert!(!copy(&["-rT", "project", &named]).await?.status.success());
        assert!(!saved.join("escape").is_symlink());
        assert!(!copy(&["upload/file", &destination]).await?.status.success());
        fs::remove_file(local.join("escape"))?;

        fs::remove_file(saved.join("sub/link"))?;
        symlink(root.join("outside"), saved.join("sub/link"))?;
        output(copy(&["-rT", "--refresh", "project", &named]).await?)?;
        assert_eq!(fs::read_link(saved.join("sub/link"))?, Path::new("../file"));
        assert_eq!(fs::read(root.join("outside"))?, b"outside");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn recursive_copy_requires_approval_for_external_link_text() -> Result<()> {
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

        let source = origin.join("project");
        fs::create_dir_all(source.join(".venv/bin"))?;
        File::create(source.join("payload"))?.set_len(2 * 1024 * 1024)?;
        let external_target = origin.join("external");
        assert!(
            Command::new("mkfifo")
                .arg(&external_target)
                .status()
                .await?
                .success()
        );
        let binary = source.join(".venv/bin/python3");
        symlink(&external_target, &binary)?;
        symlink("python3", source.join(".venv/bin/python"))?;
        let remote = format!("origin:{}", source.display());
        let granted = format!("target:{}/project", inbox.display());

        let mut progress = Vec::new();
        for (operation, from, to) in [
            ("upload", source.to_str().unwrap(), granted.as_str()),
            ("download", remote.as_str(), "received"),
            ("relay", remote.as_str(), granted.as_str()),
        ] {
            let rejected = copy(&["-rT", "--progress", from, to]).await?;
            assert!(!rejected.status.success());
            let message = String::from_utf8_lossy(&rejected.stderr);
            assert!(message.contains(".venv/bin/python3"), "{message}");
            assert!(message.contains("--allow-external-links"), "{message}");
            if message.lines().any(|line| line.ends_with('%')) {
                progress.push((operation, message.into_owned()));
            }
        }
        assert!(
            progress.is_empty(),
            "A rejected tree sent data: {progress:?}"
        );
        assert!(!root.join("received").exists());
        assert!(!inbox.join("project").exists());

        let flags = ["-rT", "--allow-external-links"];
        output(copy(&[flags[0], flags[1], &remote, "received"]).await?)?;
        output(copy(&[flags[0], flags[1], "received", &granted]).await?)?;
        let relay = format!("target:{}/relayed", inbox.display());
        output(copy(&[flags[0], flags[1], &remote, &relay]).await?)?;
        let local_link = root.join("received/.venv/bin/python3");
        let saved_link = inbox.join("project/.venv/bin/python3");
        for tree in [
            root.join("received"),
            inbox.join("project"),
            inbox.join("relayed"),
        ] {
            check_environment_links(&tree, &external_target)?;
        }

        let outside = target.join("outside");
        fs::write(&outside, b"outside")?;
        symlink(&target, inbox.join("through-link"))?;
        let no_grant = format!("target:{}/outside", target.display());
        let through_link = format!("target:{}/through-link/", inbox.display());
        for destination in [&no_grant, &through_link] {
            assert!(
                !copy(&["-r", flags[1], "received", destination])
                    .await?
                    .status
                    .success()
            );
        }

        symlink(&target, root.join("through-link"))?;
        let through_local_link =
            copy(&[flags[0], flags[1], &remote, "through-link/inside"]).await?;
        assert!(!through_local_link.status.success());
        assert!(!target.join("inside").exists());

        fs::remove_file(&binary)?;
        symlink("../../missing", &binary)?;
        let conflict = copy(&[flags[0], flags[1], &remote, "received"]).await?;
        assert!(!conflict.status.success());
        assert!(String::from_utf8_lossy(&conflict.stderr).contains(".venv/bin/python3"));
        assert_eq!(fs::read_link(&local_link)?, external_target);

        output(copy(&[flags[0], "--refresh", &remote, "received"]).await?)?;
        output(copy(&[flags[0], "--refresh", &remote, &granted]).await?)?;
        for link in [&local_link, &saved_link] {
            assert_eq!(fs::read_link(link)?, Path::new("../../missing"));
        }
        assert_eq!(fs::read(outside)?, b"outside");
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn recursive_batch_checks_later_links_before_any_payload() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (desk, _socket) = workspace()?;
        let (origin, _origin_socket) = workspace()?;
        let (target, _target_socket) = workspace()?;
        let root = fs::canonicalize(desk.path())?;
        let origin = fs::canonicalize(origin.path())?;
        let target = fs::canonicalize(target.path())?;
        let _publishers = serve_relay(&root, &origin, &target).await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), "");

        let sources = ["first", "regular", "last"].map(|name| origin.join(name));
        let [first, regular, last] = &sources;
        fs::create_dir(first)?;
        fs::write(first.join("body"), b"first tree")?;
        fs::write(regular, b"regular file")?;
        fs::create_dir(last)?;
        fs::write(last.join("body"), b"last tree")?;
        symlink("../regular", last.join("link"))?;
        let remote = sources
            .each_ref()
            .map(|path| format!("origin:{}", path.display()));
        let local = sources.each_ref().map(|path| path.to_str().unwrap());

        let received = root.join("received");
        fs::create_dir(&received)?;
        let local_target = format!("{}/", received.display());
        let inbox = target.join("inbox");
        let remote_target = format!("target:{}/", inbox.display());
        let routes = [
            (local, remote_target.as_str(), inbox.as_path()),
            (
                remote.each_ref().map(String::as_str),
                &local_target,
                &received,
            ),
            (
                remote.each_ref().map(String::as_str),
                &remote_target,
                &inbox,
            ),
        ];
        for ([first, regular, last], to, destination) in routes {
            let rejected = copy(&["-r", "--progress", first, regular, last, to]).await?;
            assert!(!rejected.status.success());
            let message = String::from_utf8_lossy(&rejected.stderr);
            assert!(message.contains("item 3 of 3"), "{message}");
            assert!(message.contains("--allow-external-links"), "{message}");
            assert!(
                !message.lines().any(|line| line.ends_with('%')),
                "{message}"
            );
            assert!(fs::read_dir(destination)?.next().is_none());
        }

        fs::remove_file(last.join("link"))?;
        symlink("body", last.join("link"))?;
        for ([first, regular, last], to, destination) in routes {
            output(copy(&["-r", first, regular, last, to]).await?)?;
            assert_eq!(fs::read(destination.join("first/body"))?, b"first tree");
            assert_eq!(fs::read(destination.join("regular"))?, b"regular file");
            assert_eq!(fs::read(destination.join("last/link"))?, b"last tree");
        }
        Ok(())
    })
    .await?
}

fn check_environment_links(tree: &Path, target: &Path) -> Result<()> {
    assert_eq!(fs::read_link(tree.join(".venv/bin/python3"))?, target);
    assert_eq!(
        fs::read_link(tree.join(".venv/bin/python"))?,
        Path::new("python3")
    );
    assert_eq!(fs::metadata(tree.join("payload"))?.len(), 2 * 1024 * 1024);
    Ok(())
}
