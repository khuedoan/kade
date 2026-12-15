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
