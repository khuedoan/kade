use super::merge::{DestinationAccess, Prepared, Publication, Stage, check_space};
use super::{
    ArchivePolicy, Contents, LinkPolicy, MAX_ENTRIES, MAX_TREE_PATH_BYTES, MetadataPolicy,
    SourceLimits, TreeUsage, check_copy_source, open, unpack,
};
use anyhow::Result;
use std::cell::Cell;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::sync::Arc;
use tar::{Archive, EntryType, Header};
use tempfile::tempdir;

#[test]
fn payload_space_is_checked_on_the_open_destination() -> Result<()> {
    let root = tempdir()?;
    let directory = fs::File::open(root.path())?;
    check_space(&directory, 0)?;
    assert_eq!(
        check_space(&directory, u64::MAX).unwrap_err().kind(),
        ErrorKind::StorageFull
    );
    assert!(fs::read_dir(root.path())?.next().is_none());
    Ok(())
}

#[test]
fn a_refused_tree_does_not_consume_the_remaining_batch_budget() -> Result<()> {
    let mut usage = TreeUsage {
        entries: MAX_ENTRIES - 2,
        path_bytes: MAX_TREE_PATH_BYTES - 4,
    };
    for (entries, path_bytes) in [(3, 3), (1, 5)] {
        let error = usage
            .reserve(&TreeUsage {
                entries,
                path_bytes,
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }
    usage.reserve(&TreeUsage {
        entries: 2,
        path_bytes: 4,
    })?;
    assert_eq!(
        (usage.entries, usage.path_bytes),
        (MAX_ENTRIES, MAX_TREE_PATH_BYTES)
    );
    Ok(())
}

#[test]
fn files_and_folders_share_the_same_root_checks() -> Result<()> {
    let root = tempdir()?;
    let file = root.path().join("file");
    fs::write(&file, [1, 2])?;
    assert_eq!(
        open(&file, false, 2, || false)?.contents(),
        Contents::File(None)
    );
    open(&file, true, 1, || false).unwrap_err();
    open(root.path(), false, 4096, || false).unwrap_err();
    let link = root.path().join("link");
    symlink(root.path(), &link)?;
    for path in [&link, &link.join(""), &link.join(".")] {
        open(path, true, 4096, || false).unwrap_err();
    }
    Ok(())
}

#[test]
fn unix_copy_checks_tree_entries_with_unix_names() -> Result<()> {
    let folder = tempdir()?;
    let path = folder.path().canonicalize()?;
    for name in ["Icon\r", "a\tb", "draft\nname", "a\\b", "escape\x1b"] {
        fs::write(path.join(name), b"kept")?;
    }
    let policy = ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::Internal);
    let limits = SourceLimits {
        file: 8192,
        tree: 8192,
    };
    check_copy_source(&path, true, limits, policy, || false)?;
    Ok(())
}

#[test]
fn directory_budget_counts_padding_and_both_end_blocks() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().canonicalize()?;
    fs::write(path.join("a"), [1])?;
    let limits = SourceLimits {
        file: 2048,
        tree: 2048,
    };
    let policy = ArchivePolicy::Plain;
    let size = check_copy_source(&path, true, limits, policy, || false)?;
    let file = open(&path, true, 2048, || false)?.archive()?;
    assert_eq!(size, file.metadata()?.len());
    assert_eq!(file.metadata()?.len(), 2048);
    open(&path, true, 2047, || false).unwrap_err();

    file.set_len(1536)?;
    let destination = tempdir()?;
    assert!(unpack(file, &destination.path().join("partial"), 2048, || false).is_err());
    Ok(())
}

#[test]
fn invalid_archive_lengths_do_not_publish_staged_entries() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(fs::File::open(root.path())?);
    for (kind, size, contents) in [
        (EntryType::Regular, u64::MAX, &[][..]),
        (EntryType::GNULongName, 4097, &[][..]),
        (EntryType::GNULongName, 4, &b"a/b\0"[..]),
        (EntryType::GNULongName, 4, &b"abcd"[..]),
    ] {
        let stage = Arc::new(Stage::create(&parent, ".copy-")?);
        let mut payload = Vec::new();
        let mut header = Header::new_ustar();
        header.set_path("entry")?;
        header.set_entry_type(kind);
        header.set_size(size);
        header.set_cksum();
        payload.write_all(header.as_bytes())?;
        if !contents.is_empty() {
            let mut block = [0; 512];
            block[..contents.len()].copy_from_slice(contents);
            payload.write_all(&block)?;
        }
        payload.write_all(&[0; 1024])?;
        let limit = payload.len() as u64;
        let result = stage.extract_bytes(&payload, ArchivePolicy::Plain, limit);
        assert!(result.is_err(), "accepted {kind:?} of size {size}");
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn copy_archive_rejects_special_entry_types() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(fs::File::open(root.path())?);
    for kind in [EntryType::Fifo, EntryType::Char, EntryType::Block] {
        let stage = Arc::new(Stage::create(&parent, ".copy-")?);
        let mut payload = Vec::new();
        let mut header = Header::new_ustar();
        header.set_path("special")?;
        header.set_entry_type(kind);
        header.set_size(0);
        header.set_cksum();
        payload.write_all(header.as_bytes())?;
        payload.write_all(&[0; 1024])?;
        let policy = ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::Internal);
        let Err(error) = stage.extract_bytes(&payload, policy, 4096) else {
            panic!("accepted {kind:?}");
        };
        assert_eq!(
            error.to_string(),
            r#"Folder entry "special". Invalid folder entry type"#
        );
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn a_measured_folder_keeps_its_root_mode_during_packing() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().canonicalize()?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750))?;
    let policy = ArchivePolicy::Copy(MetadataPolicy::PreserveMode, LinkPolicy::Internal);
    let limits = SourceLimits {
        file: 4096,
        tree: 4096,
    };
    let source = super::open_checked(&path, true, limits, policy, || false)?;
    let size = source.size();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    let bytes = source.archive_bytes()?;
    assert_eq!(size, bytes.len() as u64);
    let mut archive = Archive::new(&bytes[..]);
    let mut entries = archive.entries()?;
    let root = entries
        .next()
        .expect("a preserved directory has a root header")?;
    assert!(root.header().entry_type().is_dir());
    assert_eq!(root.header().mode()?, 0o750);
    assert!(entries.next().is_none());
    Ok(())
}

#[test]
fn folder_size_changes_after_measurement_fail_before_commit() -> Result<()> {
    let root = tempdir()?;
    let file = root.path().join("project");
    fs::write(&file, [0; 2048])?;
    for next in [1, 2048] {
        let super::Source::Directory(folder) = open(root.path(), true, 4096, || false)? else {
            panic!("expected a directory");
        };
        fs::write(&file, vec![0; next])?;
        folder.write_to(io::sink(), || false).unwrap_err();
    }
    Ok(())
}

#[test]
fn cancel_during_a_file_read_stops_the_transfer() -> Result<()> {
    let root = tempdir()?;
    fs::write(root.path().join("a"), vec![0; 128 * 1024])?;
    let reads = Cell::new(0);
    let cancel = || {
        reads.set(reads.get() + 1);
        reads.get() > 5
    };

    let super::Source::Directory(folder) = open(root.path(), true, 256 * 1024, || false)? else {
        panic!("expected a directory");
    };
    let error = folder.write_to(io::sink(), cancel).unwrap_err();
    assert!(reads.get() > 5);
    assert!(error.to_string().contains("Transfer canceled"));
    let file = open(root.path(), true, 256 * 1024, || false)?.archive()?;
    let destination = tempdir()?;
    reads.set(0);
    let error = unpack(file, &destination.path().join("out"), 256 * 1024, cancel).unwrap_err();
    assert!(error.to_string().contains("Transfer canceled"));
    Ok(())
}

#[test]
fn extraction_cannot_escape_or_create_links() -> Result<()> {
    let root = tempdir()?;
    for (i, (path, kind)) in [
        ("../out", EntryType::Regular),
        ("/root", EntryType::Regular),
        ("file", EntryType::Symlink),
        ("file", EntryType::Link),
        ("file", EntryType::Fifo),
    ]
    .into_iter()
    .enumerate()
    {
        let mut header = Header::new_ustar();
        header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
        header.set_entry_type(kind);
        header.set_size(0);
        header.set_cksum();
        let mut file = tempfile::tempfile()?;
        file.write_all(header.as_bytes())?;
        file.write_all(&[0; 1024])?;
        let target = root.path().join(i.to_string());
        assert!(unpack(file, &target, 4096, || false).is_err());
        assert_eq!(fs::read_dir(target)?.count(), 0);
    }
    assert!(!root.path().join("out").exists());
    Ok(())
}

#[test]
fn invalid_file_metadata_discards_the_staged_tree() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(fs::File::open(root.path())?);
    for (mode, seconds, nanos) in [
        (0o7755, 0, 0_u32),
        (0o644, 0, 0),
        (0o700, 0, 1_000_000_000),
        (0o600, 10_000_000_000, 0),
    ] {
        let stage = Arc::new(Stage::create(&parent, ".copy-")?);
        let mut payload = Vec::new();
        let mut header = Header::new_ustar();
        header.set_path("file")?;
        header.set_entry_type(EntryType::Regular);
        header.set_size(0);
        header.set_mode(mode);
        header.set_mtime(seconds);
        header.as_ustar_mut().unwrap().pad[..4].copy_from_slice(&nanos.to_be_bytes());
        header.set_cksum();
        payload.write_all(header.as_bytes())?;
        payload.write_all(&[0; 1024])?;
        let result = stage.extract_bytes(
            &payload,
            ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::Internal),
            1536,
        );
        assert!(matches!(result, Err(error) if error.kind() == ErrorKind::InvalidData));
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
    }
    Ok(())
}

fn prepare_file(parent: &Arc<fs::File>, bytes: &[u8]) -> io::Result<Prepared> {
    let stage = Arc::new(Stage::create(parent, ".copy-")?);
    let mut payload = stage.payload()?;
    payload.write_all(bytes)?;
    stage.finish_file(payload, None, 64, || false)?.prepare(
        Arc::clone(parent),
        "saved".into(),
        Publication::Create,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    )
}

#[test]
fn competing_copies_keep_the_first_file_and_remove_both_stages() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(fs::File::open(root.path())?);
    let first = prepare_file(&parent, b"first")?;
    let second = prepare_file(&parent, b"second")?;
    assert_eq!(first.commit()?.get(), 1);
    let (count, _, error) = second.commit().unwrap_err().into_parts();
    assert_eq!(count.get(), 0);
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(root.path().join("saved"))?, b"first");
    for entry in fs::read_dir(root.path())? {
        let name = entry?.file_name();
        assert!(name == "saved" || name == "._saved", "{name:?}");
    }
    Ok(())
}

#[test]
fn a_competing_dot_file_survives_publication() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(fs::File::open(root.path())?);
    let copy = prepare_file(&parent, b"incoming")?;
    let existing = root.path().join("._saved");
    fs::write(&existing, b"independent")?;
    let result = copy.commit();
    assert_eq!(fs::read(existing)?, b"independent");
    let target = root.path().join("saved");
    match result {
        Ok(_) => assert_eq!(fs::read(target)?, b"incoming"),
        Err(error) => {
            let (count, _, error) = error.into_parts();
            assert_eq!(count.get(), 0);
            assert_eq!(error.kind(), ErrorKind::AlreadyExists);
            assert!(!target.exists());
        }
    }
    Ok(())
}

#[test]
fn discarding_a_copy_reservation_removes_the_stage() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(fs::File::open(root.path())?);
    let stage = Stage::create(&parent, ".copy-")?;
    stage.reserve("café-e\u{301}.txt".as_ref())?;
    drop(stage);
    assert_eq!(fs::read_dir(root.path())?.count(), 0);
    Ok(())
}

#[test]
fn project_copies_merge_new_members_and_keep_explicit_dot_files() -> Result<()> {
    let root = tempdir()?;
    let source = root.path().join("source");
    let target = root.path().join("target");
    fs::create_dir_all(source.join("src"))?;
    fs::write(source.join("src/main"), b"original")?;
    fs::write(source.join("._notes"), b"notes")?;
    let parent = Arc::new(fs::File::open(root.path())?);
    let copy = |publication| -> Result<_> {
        let archive = open(&source, true, 128 * 1024, || false)?;
        let stage = Arc::new(Stage::create(&parent, ".copy-")?);
        let staged =
            stage.extract_bytes(&archive.archive_bytes()?, ArchivePolicy::Plain, 128 * 1024)?;
        let prepared = staged.prepare(
            Arc::clone(&parent),
            "target".into(),
            publication,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        )?;
        Ok(prepared.commit()?.get())
    };

    copy(Publication::Create)?;
    fs::write(source.join("src/main"), b"updated")?;
    fs::write(source.join("src/café"), b"new")?;
    fs::create_dir(source.join("empty"))?;
    copy(Publication::Refresh)?;
    assert_eq!(copy(Publication::Reconcile)?, 0);
    assert_eq!(fs::read(target.join("src/main"))?, b"updated");
    assert_eq!(fs::read(target.join("src/café"))?, b"new");
    assert_eq!(fs::read(target.join("._notes"))?, b"notes");
    assert!(target.join("empty").is_dir());
    Ok(())
}

#[test]
fn refresh_rechecks_owner_execute_before_replacing_a_file() -> Result<()> {
    let root = tempdir()?;
    let target = root.path().join("saved");
    fs::write(&target, b"old")?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
    let parent = Arc::new(fs::File::open(root.path())?);
    let stage = Arc::new(Stage::create(&parent, ".copy-")?);
    let mut payload = stage.payload()?;
    payload.write_all(b"new")?;
    let staged = stage.finish_file(payload, None, 3, || false)?;
    let prepared = staged.prepare(
        parent,
        "saved".into(),
        Publication::Refresh,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    )?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
    assert_eq!(
        prepared.commit().unwrap_err().into_parts().2.kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&target)?, b"old");
    assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o7777, 0o700);
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}
