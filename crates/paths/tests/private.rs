//! Check private file handles and exclusive locks.

use rustix::io::Errno;
use std::io::{ErrorKind, Result, Write as _};
use std::os::unix::fs::{self as unix, PermissionsExt as _};
use std::path::Path;
use std::{fs, io};

#[test]
fn directory_checks_apply_after_creation_and_on_reuse() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("nested/kade");
    assert_eq!(
        kade_paths::check_private_directory(&dir)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert!(!dir.exists());
    kade_paths::private_directory(&dir)?;
    kade_paths::check_private_directory(&dir)?;
    kade_paths::private_directory(&dir)?;
    let alias = root.path().join("alias");
    unix::symlink(&dir, &alias)?;
    assert_eq!(
        kade_paths::private_directory(&alias).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o701))?;
    assert_eq!(
        kade_paths::private_directory(&dir).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        kade_paths::private_directory(Path::new("relative"))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    Ok(())
}

#[test]
fn private_file_checks_the_handle_that_supplies_the_contents() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("identity");
    assert!(kade_paths::open_private(&path)?.is_none());
    kade_paths::create_private(&path)?;
    assert!(kade_paths::open_private(&path)?.is_some());
    kade_paths::open_private(root.path()).expect_err("Directory");

    fs::write(&path, "original")?;
    for bit in [0o040, 0o020, 0o010, 0o004, 0o002, 0o001] {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600 | bit))?;
        assert_eq!(
            kade_paths::open_private(&path).unwrap_err().kind(),
            ErrorKind::PermissionDenied,
            "Mode bit {bit:o}"
        );
    }

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let checked = kade_paths::open_private(&path)?.expect("private file");

    let replacement = root.path().join("next");
    fs::write(&replacement, "replacement")?;
    fs::rename(&replacement, &path)?;

    assert_eq!(io::read_to_string(checked)?, "original");
    assert_eq!(fs::read_to_string(path)?, "replacement");

    Ok(())
}

#[test]
fn the_listener_lock_is_exclusive_and_rejects_symlinks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("listener.lock");
    let first = kade_paths::lock(&path)?;
    let busy = kade_paths::lock(&path).unwrap_err();
    assert_eq!(busy.kind(), ErrorKind::WouldBlock);
    drop(first);
    drop(kade_paths::lock(&path)?);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
    assert_eq!(
        kade_paths::lock(&path).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    let alias = root.path().join("alias");
    unix::symlink(&path, &alias)?;
    let symlink = kade_paths::lock(&alias).unwrap_err();
    assert_eq!(symlink.raw_os_error(), Some(Errno::LOOP.raw_os_error()));

    Ok(())
}

#[test]
fn only_a_complete_write_replaces_private_state() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("state/record");
    kade_paths::install_private(&path, b"saved")?;
    assert_eq!(
        kade_paths::install_private(&path, b"other")
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    let error = kade_paths::replace_private(&path, |file| {
        file.write_all(b"incomplete")?;
        file.flush()?;
        Err(io::Error::from(ErrorKind::WriteZero))
    })
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::WriteZero);
    assert_eq!(fs::read(&path)?, b"saved");
    assert_eq!(fs::read_dir(path.parent().unwrap())?.count(), 1);
    kade_paths::replace_private(&path, |file| file.write_all(b"complete"))?;
    assert!(kade_paths::open_private(&path)?.is_some());
    assert_eq!(kade_paths::read_private(&path, 8)?.unwrap(), b"complete");
    assert_eq!(
        kade_paths::read_private(&path, 7).unwrap_err().kind(),
        ErrorKind::FileTooLarge
    );
    kade_paths::remove_state_file(&path)?;
    kade_paths::remove_state_file(&path)?;
    assert!(kade_paths::read_private(&path, 0)?.is_none());
    Ok(())
}
