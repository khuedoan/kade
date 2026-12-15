use super::{ArchivePolicy, FileMetadata, LinkPolicy, MetadataPolicy};
use crate::transfer::merge::{DestinationAccess, Publication, Stage, Staged};
use anyhow::Result;
use std::fs::{self, File, Permissions};
use std::io;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use tar::{EntryType, Header};

#[test]
fn private_projects_accept_legacy_members_and_reject_public_permissions() -> Result<()> {
    let mut header = Header::new_ustar();
    header.set_entry_type(EntryType::Regular);
    header.set_size(0);
    assert_eq!(ArchivePolicy::Private.read_member(&header)?, None);
    header.set_mtime(1);
    for mode in [0o700, 0o600] {
        header.set_mode(mode);
        let metadata = ArchivePolicy::Private.read_member(&header)?.unwrap();
        assert_eq!(u32::from(metadata.mode()), mode);
    }
    for mode in [0o755, 0o777, 0o4700, 0o000] {
        header.set_mode(mode);
        ArchivePolicy::Private.read_member(&header).unwrap_err();
    }
    assert_eq!(ArchivePolicy::Plain.read_member(&header)?, None);
    Ok(())
}

#[test]
fn archive_times_preserve_fractional_seconds_and_reject_a_full_second() -> Result<()> {
    let policy = MetadataPolicy::PrivateMode;
    let mut header = Header::new_ustar();
    for modified in [-1, 0, 123_456_789, 1_999_999_999] {
        let original = FileMetadata::from_wire(policy, 0o600, modified)?;
        original.write_header(&mut header);
        assert_eq!(FileMetadata::read_header(&header, policy)?, original);
    }
    header.as_ustar_mut().unwrap().pad[..4].copy_from_slice(&1_000_000_000_u32.to_be_bytes());
    assert_eq!(
        FileMetadata::read_header(&header, policy)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    Ok(())
}

fn stage_directories(parent: &Arc<File>, entries: &[(&str, u32)]) -> io::Result<Staged> {
    let stage = Arc::new(Stage::create(parent, ".copy-")?);
    let mut payload = Vec::new();
    for (name, mode) in entries {
        let mut header = Header::new_ustar();
        header.set_path(name)?;
        header.set_entry_type(EntryType::Directory);
        header.set_size(0);
        header.set_mode(*mode);
        header.set_cksum();
        payload.write_all(header.as_bytes())?;
    }
    payload.write_all(&[0; 1024])?;
    stage.extract_bytes(
        &payload,
        ArchivePolicy::Copy(MetadataPolicy::PreserveMode, LinkPolicy::Internal),
        4096,
    )
}

#[test]
fn malformed_directory_modes_leave_no_staged_entries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let parent = Arc::new(File::open(dir.path())?);
    for entries in [
        &[(".", 0o4755)][..],
        &[(".", 0o755), ("nested", 0o2755)],
        &[(".", 0o755), (".", 0o755)],
        &[("nested", 0o755), (".", 0o755)],
    ] {
        let Err(error) = stage_directories(&parent, entries) else {
            panic!("Invalid directory metadata was accepted");
        };
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn older_archives_keep_private_directory_modes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let parent = Arc::new(File::open(dir.path())?);
    stage_directories(&parent, &[("nested", 0)])?
        .prepare(
            parent,
            "saved".into(),
            Publication::Create,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        )?
        .commit()?;
    for path in ["saved", "saved/nested"] {
        assert_eq!(
            fs::metadata(dir.path().join(path))?.permissions().mode() & 0o777,
            0o700
        );
    }
    Ok(())
}

#[test]
fn blocked_publication_cleans_up_restrictive_staged_directories() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let parent = Arc::new(File::open(dir.path())?);
    let planned = stage_directories(
        &parent,
        &[(".", 0o555), ("nested", 0), ("nested/secret", 0o555)],
    )?
    .prepare(
        parent,
        "saved".into(),
        Publication::Create,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    )?;
    let saved = dir.path().join("saved");
    fs::create_dir(&saved)?;
    fs::write(saved.join("local"), b"existing")?;
    let (published, entry, cause) = planned.commit().unwrap_err().into_parts();
    assert_eq!(published.get(), 0);
    assert!(entry.as_os_str().is_empty());
    assert_eq!(cause.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(saved.join("local"))?, b"existing");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn mode_refresh_conflicts_with_a_concurrent_directory_mode_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let parent = Arc::new(File::open(dir.path())?);
    let saved = dir.path().join("saved");
    fs::create_dir(&saved)?;
    fs::set_permissions(&saved, Permissions::from_mode(0o700))?;
    let planned = stage_directories(&parent, &[(".", 0o755)])?.prepare(
        parent,
        "saved".into(),
        Publication::Refresh,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    )?;
    fs::set_permissions(&saved, Permissions::from_mode(0o750))?;
    let (published, entry, cause) = planned.commit().unwrap_err().into_parts();
    assert_eq!(published.get(), 0);
    assert!(entry.as_os_str().is_empty());
    assert_eq!(cause.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::metadata(saved)?.permissions().mode() & 0o777, 0o750);
    Ok(())
}

#[test]
fn copied_permissions_follow_the_requested_policy() -> Result<()> {
    let source = MetadataPolicy::PreserveMode;
    for mode in [0, 0o400, 0o644, 0o750, 0o777] {
        assert_eq!(FileMetadata::from_wire(source, mode, 0)?.mode(), mode);
    }
    for mode in [0o1750, 0o2750, 0o4750] {
        assert_eq!(
            FileMetadata::from_wire(source, mode, 0).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
    for (policy, mode) in [
        (MetadataPolicy::PrivateMode, 0o644),
        (MetadataPolicy::Discard, 0o600),
    ] {
        assert_eq!(
            FileMetadata::from_wire(policy, mode, 0).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
    Ok(())
}

#[test]
fn refresh_installs_an_unreadable_mode_after_checking_the_tree() -> Result<()> {
    let root = tempfile::tempdir()?;
    let target = root.path().join("saved");
    fs::create_dir(&target)?;
    fs::write(target.join("file"), b"old")?;
    let parent = Arc::new(File::open(root.path())?);
    let stage = Arc::new(Stage::create(&parent, ".copy-")?);

    let mut payload = Vec::new();
    let mut header = Header::new_ustar();
    header.set_path(Path::new("file"))?;
    header.set_entry_type(EntryType::Regular);
    header.set_size(0);
    header.set_mode(0);
    header.set_mtime(0);
    header.set_cksum();
    payload.write_all(header.as_bytes())?;
    payload.write_all(&[0; 1024])?;

    let staged = stage.extract_bytes(
        &payload,
        ArchivePolicy::Copy(MetadataPolicy::PreserveMode, LinkPolicy::Internal),
        1536,
    )?;
    staged
        .prepare(
            parent,
            "saved".into(),
            Publication::Refresh,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        )?
        .commit()?;

    let file = fs::metadata(target.join("file"))?;
    assert_eq!(file.permissions().mode() & 0o7777, 0);
    assert_eq!(file.len(), 0);
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}
