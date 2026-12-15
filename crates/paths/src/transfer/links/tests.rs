use crate::transfer::merge::{DestinationAccess, Publication, Stage, Staged};
use crate::transfer::{ArchivePolicy, LinkPolicy, MetadataPolicy, SourceLimits, open_checked};
use anyhow::Result;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::Path;
use std::sync::Arc;
use tar::{EntryType, Header};
use tempfile::tempdir;

const LIMIT: u64 = 32 * 1024;
const LIMITS: SourceLimits = SourceLimits {
    file: LIMIT,
    tree: LIMIT,
};
const INTERNAL: ArchivePolicy =
    ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::Internal);
const EXTERNAL: ArchivePolicy =
    ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::AllowExternal);

fn stage(source: &Path, parent: &Arc<File>, policy: ArchivePolicy) -> Result<Staged> {
    let archive = open_checked(source, true, LIMITS, policy, || false)?;
    let stage = Arc::new(Stage::create(parent, ".copy-")?);
    let payload = archive.archive_bytes()?;
    Ok(stage.extract_bytes(&payload, policy, LIMIT)?)
}

#[test]
fn copy_preserves_literal_targets_and_long_names() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    fs::create_dir(&source)?;
    let parent = Arc::new(File::open(&root)?);
    let long_target = format!("./{}//{}", "u".repeat(80), "v".repeat(80));
    let long_name = "l".repeat(140);
    let targets = [
        (long_name.as_str(), Path::new(&long_target)),
        ("nonutf8", Path::new(OsStr::from_bytes(b"missing-\xff"))),
        ("dot", Path::new("./")),
        ("loop-a", Path::new("loop-b")),
        ("loop-b", Path::new("loop-a")),
        ("relative", Path::new("missing")),
        ("absolute", Path::new("/missing")),
        ("external", Path::new("../missing")),
    ];
    for (name, target) in targets {
        symlink(target, source.join(name))?;
    }

    let error = open_checked(&source, true, LIMITS, ArchivePolicy::Plain, || false).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .ends_with("For a symbolic link, select its target directly")
    );
    stage(&source, &parent, EXTERNAL)?
        .prepare(
            Arc::clone(&parent),
            "saved".into(),
            Publication::Create,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        )?
        .commit()?;

    for (name, target) in targets {
        let actual = fs::read_link(root.join("saved").join(name))?;
        assert_eq!(actual.as_os_str(), target.as_os_str());
    }

    for name in ["absolute", "external"] {
        fs::remove_file(source.join(name))?;
    }
    stage(&source, &parent, INTERNAL)?
        .prepare(
            parent,
            "internal".into(),
            Publication::Create,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        )?
        .commit()?;
    assert_eq!(
        fs::read_link(root.join("internal/relative"))?,
        Path::new("missing")
    );
    assert_eq!(
        fs::read_link(root.join("internal/loop-b"))?,
        Path::new("loop-a")
    );
    Ok(())
}

#[test]
fn staged_archive_rejects_unsafe_links_before_publication() -> Result<()> {
    let root = tempdir()?;
    let outside = root.path().join("outside");
    fs::write(&outside, b"outside")?;
    let parent = Arc::new(File::open(root.path())?);
    for (policy, target, extra) in [
        (INTERNAL, "../outside", None),
        (INTERNAL, "/outside", None),
        (EXTERNAL, ".", Some("link/new")),
        (EXTERNAL, ".", Some("link")),
        (ArchivePolicy::Plain, ".", None),
    ] {
        let stage = Arc::new(Stage::create(&parent, ".copy-")?);
        let mut payload = Vec::new();
        let mut header = Header::new_ustar();
        header.set_path("link")?;
        header.set_link_name_literal(target)?;
        header.set_entry_type(EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();
        payload.write_all(header.as_bytes())?;
        if let Some(path) = extra {
            let mut header = Header::new_ustar();
            header.set_path(path)?;
            header.set_entry_type(EntryType::Directory);
            header.set_size(0);
            header.set_cksum();
            payload.write_all(header.as_bytes())?;
        }
        payload.write_all(&[0; 1024])?;
        let Err(error) = stage.extract_bytes(&payload, policy, 4096) else {
            anyhow::bail!("The stage accepted {target} with {extra:?}");
        };
        assert!(error.to_string().contains("link"), "{error}");
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        assert_eq!(fs::read(&outside)?, b"outside");
    }
    Ok(())
}

#[test]
fn archive_rejects_invalid_long_link_records() -> Result<()> {
    let root = tempdir()?;
    let parent = Arc::new(File::open(root.path())?);
    for (bytes, next) in [
        (&b"target"[..], Some(EntryType::Symlink)),
        (&b"one\0two\0"[..], Some(EntryType::Symlink)),
        (&b"target\0"[..], Some(EntryType::Directory)),
        (&b"target\0"[..], Some(EntryType::GNULongLink)),
        (&b"target\0"[..], None),
    ] {
        let stage = Arc::new(Stage::create(&parent, ".copy-")?);
        let mut payload = Vec::new();
        let mut header = Header::new_gnu();
        header.set_path("long-link")?;
        header.set_entry_type(EntryType::GNULongLink);
        header.set_size(bytes.len() as u64);
        header.set_cksum();
        payload.write_all(header.as_bytes())?;
        let mut block = [0; 512];
        block[..bytes.len()].copy_from_slice(bytes);
        payload.write_all(&block)?;
        if let Some(kind) = next {
            let mut header = Header::new_ustar();
            header.set_path("entry")?;
            header.set_entry_type(kind);
            header.set_size(0);
            header.set_cksum();
            payload.write_all(header.as_bytes())?;
        }
        payload.write_all(&[0; 1024])?;

        assert!(
            stage.extract_bytes(&payload, EXTERNAL, LIMIT).is_err(),
            "accepted long link record {bytes:?} followed by {next:?}"
        );
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn preparation_preserves_nested_merge_error_kinds() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    let saved = root.join("saved");
    fs::create_dir_all(source.join("nested"))?;
    fs::create_dir_all(saved.join("nested"))?;
    fs::write(source.join("nested/file"), b"new")?;
    fs::write(saved.join("nested/file"), b"old")?;
    fs::set_permissions(saved.join("nested/file"), Permissions::from_mode(0o600))?;
    let parent = Arc::new(File::open(&root)?);
    let prepare = |publication| -> Result<_> {
        Ok(stage(&source, &parent, INTERNAL)?.prepare(
            Arc::clone(&parent),
            "saved".into(),
            publication,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        ))
    };

    let Err(conflict) = prepare(Publication::Reconcile)? else {
        anyhow::bail!("Reconciliation accepted different contents");
    };
    assert_eq!(conflict.kind(), ErrorKind::AlreadyExists);
    assert!(conflict.to_string().contains("nested/file"));

    fs::set_permissions(saved.join("nested/file"), Permissions::from_mode(0o664))?;
    let Err(access) = prepare(Publication::Refresh)? else {
        anyhow::bail!("Refresh accepted a group-writable destination");
    };
    assert_eq!(access.kind(), ErrorKind::PermissionDenied);
    assert!(access.to_string().contains("nested/file"));
    assert_eq!(fs::read(saved.join("nested/file"))?, b"old");
    Ok(())
}

#[test]
fn refresh_replaces_unix_leaves_by_name_and_counts_each_rename() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    let saved = root.join("saved");
    let sibling = root.join("sibling");
    fs::create_dir(&source)?;
    fs::create_dir(&saved)?;
    fs::write(&sibling, b"old")?;
    fs::set_permissions(&sibling, Permissions::from_mode(0o644))?;
    for name in ["linked-a", "linked-b", "becomes-link"] {
        fs::hard_link(&sibling, saved.join(name))?;
    }
    for (name, bytes) in [
        ("linked-a", b"first".as_slice()),
        ("linked-b", b"second"),
        ("becomes-file", b"regular"),
    ] {
        fs::write(source.join(name), bytes)?;
    }
    symlink("linked-a", source.join("becomes-link"))?;
    symlink("../sibling", saved.join("becomes-file"))?;
    fs::create_dir(source.join("unrelated"))?;
    fs::write(saved.join("unrelated"), b"local")?;
    let parent = Arc::new(File::open(&root)?);
    let prepare = |publication, access| -> Result<_> {
        Ok(stage(&source, &parent, INTERNAL)?.prepare(
            Arc::clone(&parent),
            "saved".into(),
            publication,
            access,
            || false,
        ))
    };

    let refresh = || prepare(Publication::Refresh, DestinationAccess::OwnerOnlyWrite);
    let Err(error) = refresh()? else {
        anyhow::bail!("Refresh accepted a file where a directory was required");
    };
    assert!(error.to_string().contains("unrelated"), "{error}");
    let inode = fs::metadata(&sibling)?.ino();
    assert_eq!(fs::metadata(saved.join("linked-a"))?.ino(), inode);
    assert_eq!(
        fs::read_link(saved.join("becomes-file"))?,
        Path::new("../sibling")
    );
    fs::remove_file(saved.join("unrelated"))?;
    fs::create_dir(saved.join("unrelated"))?;

    assert!(prepare(Publication::Reconcile, DestinationAccess::OwnerOnlyWrite)?.is_err());
    assert!(prepare(Publication::Refresh, DestinationAccess::Private)?.is_err());
    assert_eq!(refresh()??.commit()?.get(), 4);
    assert_eq!(fs::read(saved.join("linked-a"))?, b"first");
    assert_eq!(fs::read(saved.join("linked-b"))?, b"second");
    assert_eq!(fs::read(saved.join("becomes-file"))?, b"regular");
    assert_eq!(
        fs::metadata(saved.join("becomes-file"))?.mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::read_link(saved.join("becomes-link"))?,
        Path::new("linked-a")
    );
    assert_eq!(fs::metadata(&sibling)?.ino(), inode);
    assert_eq!(fs::metadata(&sibling)?.mode() & 0o777, 0o644);
    assert_eq!(fs::read(&sibling)?, b"old");
    assert_eq!(refresh()??.commit()?.get(), 0);
    Ok(())
}

#[test]
fn refresh_checks_file_access_before_and_during_a_link_replacement() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    let saved = root.join("saved");
    fs::create_dir(&source)?;
    fs::create_dir(&saved)?;
    fs::set_permissions(&saved, Permissions::from_mode(0o700))?;
    symlink("missing", source.join("entry"))?;
    let file = saved.join("entry");
    fs::write(&file, b"original")?;
    fs::set_permissions(&file, Permissions::from_mode(0o664))?;

    let parent = Arc::new(File::open(&root)?);
    let prepare = |access| -> Result<_> {
        Ok(stage(&source, &parent, INTERNAL)?.prepare(
            Arc::clone(&parent),
            "saved".into(),
            Publication::Refresh,
            access,
            || false,
        ))
    };
    let Err(error) = prepare(DestinationAccess::OwnerOnlyWrite)? else {
        anyhow::bail!("Refresh accepted a group-writable file");
    };
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);

    fs::set_permissions(&file, Permissions::from_mode(0o600))?;
    let Err(error) = prepare(DestinationAccess::Private)? else {
        anyhow::bail!("A private refresh accepted a type change");
    };
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    let prepared = prepare(DestinationAccess::OwnerOnlyWrite)??;
    fs::set_permissions(&file, Permissions::from_mode(0o664))?;
    let (published, entry, cause) = prepared.commit().unwrap_err().into_parts();
    assert_eq!(published.get(), 0);
    assert_eq!(entry, Path::new("entry"));
    assert_eq!(cause.kind(), ErrorKind::PermissionDenied);
    assert!(!file.is_symlink());
    assert_eq!(fs::read(&file)?, b"original");
    Ok(())
}

#[test]
fn refresh_checks_dangling_targets_and_rechecks_the_existing_link() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    let saved = root.join("saved");
    fs::create_dir(&source)?;
    fs::create_dir(&saved)?;
    fs::write(root.join("outside"), b"outside")?;
    symlink("later", source.join("link"))?;
    symlink("old", saved.join("link"))?;
    symlink("../outside", saved.join("later"))?;
    let parent = Arc::new(File::open(&root)?);
    let prepare = |policy, publication| -> Result<_> {
        Ok(stage(&source, &parent, policy)?.prepare(
            Arc::clone(&parent),
            "saved".into(),
            publication,
            DestinationAccess::OwnerOnlyWrite,
            || false,
        )?)
    };
    let Err(error) = prepare(INTERNAL, Publication::Refresh) else {
        anyhow::bail!("Refresh accepted a dangling link redirected by the destination");
    };
    assert!(error.to_string().contains("--allow-external-links"));
    assert_eq!(fs::read_link(saved.join("link"))?, Path::new("old"));

    fs::remove_file(saved.join("later"))?;
    let prepared = prepare(INTERNAL, Publication::Refresh)?;
    symlink("../outside", saved.join("later"))?;
    let (published, entry, cause) = prepared.commit().unwrap_err().into_parts();
    assert_eq!(published.get(), 0);
    assert_eq!(entry, Path::new("link"));
    assert_eq!(cause.kind(), ErrorKind::InvalidData);
    assert!(cause.to_string().contains("--allow-external-links"));
    assert_eq!(fs::read_link(saved.join("link"))?, Path::new("old"));

    let prepared = prepare(EXTERNAL, Publication::Refresh)?;
    fs::remove_file(saved.join("link"))?;
    symlink("../outside", saved.join("link"))?;
    let (published, entry, _) = prepared.commit().unwrap_err().into_parts();
    assert_eq!(published.get(), 0);
    assert_eq!(entry, Path::new("link"));
    assert_eq!(fs::read_link(saved.join("link"))?, Path::new("../outside"));
    assert_eq!(fs::read(root.join("outside"))?, b"outside");

    prepare(EXTERNAL, Publication::Refresh)?.commit()?;
    assert_eq!(fs::read_link(saved.join("link"))?, Path::new("later"));
    let inode = fs::symlink_metadata(saved.join("link"))?.ino();
    prepare(EXTERNAL, Publication::Refresh)?.commit()?;
    assert_eq!(fs::symlink_metadata(saved.join("link"))?.ino(), inode);

    fs::remove_file(saved.join("link"))?;
    symlink("old", saved.join("link"))?;
    let Err(error) = prepare(EXTERNAL, Publication::Reconcile) else {
        anyhow::bail!("Reconcile accepted a changed symbolic link");
    };
    assert!(error.to_string().contains("link"));
    assert_eq!(fs::read_link(saved.join("link"))?, Path::new("old"));
    Ok(())
}

#[test]
fn copy_detects_an_indirect_escape_without_following_link_targets() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    fs::create_dir(&source)?;
    symlink(".", source.join("alias"))?;
    symlink("alias/../outside", source.join("escape"))?;
    let error = open_checked(&source, true, LIMITS, INTERNAL, || false).unwrap_err();
    assert!(error.to_string().contains("escape"));
    assert!(error.to_string().contains("--allow-external-links"));

    let archive = open_checked(&source, true, LIMITS, EXTERNAL, || false)?;
    let parent = Arc::new(File::open(&root)?);
    let stage = Stage::create(&parent, ".copy-")?;
    let payload = archive.archive_bytes()?;
    let error = Arc::new(stage)
        .extract_bytes(&payload, INTERNAL, LIMIT)
        .err()
        .expect("The receiver must reject the indirect escape");
    assert!(error.to_string().contains("escape"));
    assert!(error.to_string().contains("--allow-external-links"));
    assert_eq!(fs::read_dir(root)?.count(), 1);
    Ok(())
}

#[test]
fn deferred_file_modes_refuse_a_link_in_the_staged_path() -> Result<()> {
    let root = tempdir()?;
    let root = fs::canonicalize(root.path())?;
    let source = root.join("source");
    fs::create_dir_all(source.join("sub"))?;
    let script = source.join("sub/script");
    fs::write(&script, b"script")?;
    fs::set_permissions(&script, Permissions::from_mode(0o700))?;
    symlink("script", source.join("sub/link"))?;
    let outside = root.join("outside");
    fs::create_dir(&outside)?;
    let other = outside.join("script");
    fs::write(&other, b"other")?;
    fs::set_permissions(&other, Permissions::from_mode(0o600))?;
    let policy = ArchivePolicy::Copy(MetadataPolicy::PreserveMode, LinkPolicy::Internal);
    let limits = SourceLimits {
        tree: 4096,
        ..LIMITS
    };
    let archive = open_checked(&source, true, limits, policy, || false)?;

    let parent = Arc::new(File::open(&root)?);
    let stage = Arc::new(Stage::create(&parent, ".copy-")?);
    let tree = root.join(stage.name()).join("contents");
    let payload = archive.archive_bytes()?;
    let staged = stage.extract_bytes(&payload, policy, 4096)?;

    fs::rename(tree.join("sub"), tree.join("saved"))?;
    symlink(&outside, tree.join("sub"))?;
    let result = staged.prepare(
        parent,
        "target".into(),
        Publication::Create,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    );
    assert!(matches!(result, Err(error)
        if error.kind() == ErrorKind::NotADirectory
            || error.raw_os_error() == Some(Errno::LOOP.raw_os_error())
    ));
    assert!(!root.join("target").exists());
    assert_eq!(fs::metadata(other)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}
