use super::{Publisher, cli, output, run, with_input, workspace};
use anyhow::Result;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::Duration;
use tokio::time;

fn set_mode(path: &Path, mode: u32) -> Result<()> {
    fs::set_permissions(path, Permissions::from_mode(mode))?;
    Ok(())
}

fn assert_mode(path: &Path, mode: u32) -> Result<()> {
    assert_eq!(
        fs::metadata(path)?.mode() & 0o7777,
        mode,
        "{}",
        path.display()
    );
    Ok(())
}

#[tokio::test]
async fn recursive_copy_keeps_directory_modes_inside_the_destination() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = fs::canonicalize(workspace.path())?;
        let inbox = root.join("inbox");
        fs::create_dir(&inbox)?;
        set_mode(&inbox, 0o750)?;
        let id = output(run(&root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(
            &root,
            &["--allow", &id, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        let copy = |args: &[&str]| with_input(cli(&root, "client", "cp", args), &host.ticket);
        let source = root.join("site");
        let nested = source.join("nested");
        fs::create_dir_all(&nested)?;
        fs::write(nested.join("index"), b"content")?;
        set_mode(&source, 0o1755)?;
        set_mode(&nested, 0o751)?;

        let grant = format!(":{}", inbox.display());
        let remote = format!(":{}/site", inbox.display());
        let upload = ["-rT", "--preserve-mode", "site", &remote];
        let refresh = ["-rT", "--refresh", "--preserve-mode", "site", &remote];
        assert!(
            !copy(&["-rT", "--preserve-mode", "site", &grant])
                .await?
                .status
                .success()
        );
        let outside = format!(":{}/unused", root.display());
        assert!(
            !copy(&["-rT", "--preserve-mode", "site", &outside])
                .await?
                .status
                .success()
        );
        assert!(!root.join("unused").exists());

        output(copy(&upload).await?)?;
        let saved = inbox.join("site");
        let saved_nested = saved.join("nested");
        assert_mode(&saved, 0o755)?;
        assert_mode(&saved_nested, 0o751)?;

        output(copy(&["-rT", "--preserve-mode", &remote, "received"]).await?)?;
        let received = root.join("received");
        assert_mode(&received, 0o755)?;
        assert_mode(&received.join("nested"), 0o751)?;
        assert_eq!(fs::read(received.join("nested/index"))?, b"content");

        output(copy(&["-rT", &remote, "default"]).await?)?;
        assert_mode(&root.join("default"), 0o700)?;
        assert_mode(&root.join("default/nested"), 0o700)?;
        let private = output(copy(&["-r", "--preserve-mode", "site", ":"]).await?)?;
        let private = Path::new(&private);
        assert_mode(private.parent().unwrap(), 0o700)?;
        assert_mode(private, 0o700)?;
        assert_mode(&private.join("nested"), 0o700)?;
        output(copy(&["-r", "--preserve-mode", "site", ":"]).await?)?;

        let unrelated = saved.join("unrelated");
        fs::create_dir(&unrelated)?;
        set_mode(&unrelated, 0o711)?;
        set_mode(&source, 0o711)?;
        set_mode(&nested, 0o755)?;
        output(copy(&upload).await?)?;
        assert_mode(&saved, 0o755)?;
        assert_mode(&saved_nested, 0o751)?;

        let empty = source.join("empty");
        fs::create_dir(&empty)?;
        set_mode(&empty, 0o555)?;
        output(copy(&upload).await?)?;
        assert_mode(&saved.join("empty"), 0o555)?;
        let empty_target = format!(":{}/empty-root", inbox.display());
        output(copy(&["-rT", "--preserve-mode", "site/empty", &empty_target]).await?)?;
        assert_mode(&inbox.join("empty-root"), 0o555)?;

        output(copy(&["-rT", "--refresh", "site", &remote]).await?)?;
        assert_mode(&saved, 0o755)?;
        assert_mode(&saved_nested, 0o751)?;
        let inode = fs::metadata(saved_nested.join("index"))?.ino();
        output(copy(&refresh).await?)?;
        output(copy(&refresh).await?)?;
        assert_mode(&saved, 0o711)?;
        assert_mode(&saved_nested, 0o755)?;
        assert_eq!(fs::metadata(saved_nested.join("index"))?.ino(), inode);
        assert_mode(&unrelated, 0o711)?;
        assert_mode(&inbox, 0o750)?;
        assert_mode(&root, 0o700)?;
        Ok(())
    })
    .await?
}
