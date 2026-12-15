use super::{Claim, PublishedEntries, publish};
use crate::transfer::merge::{DestinationAccess, Publication, Stage, Staged};
use anyhow::Result;
use rustix::fs::FileType;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::sync::Arc;

fn staged_file(parent: &Arc<File>) -> Result<(Staged, File)> {
    let stage = Arc::new(Stage::create(parent, ".copy-")?);
    let mut file = stage.payload()?;
    file.write_all(b"complete")?;
    let opened = file.try_clone()?;
    let staged = stage.finish_file(file, None, 8, || false)?;
    Ok((staged, opened))
}

#[test]
fn publication_moves_the_finished_file_into_the_open_parent() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("folder");
    let moved = root.path().join("moved");
    fs::create_dir(&folder)?;
    let parent = Arc::new(File::open(&folder)?);
    let (staged, opened) = staged_file(&parent)?;
    let prepared = staged.prepare(
        parent,
        "saved".into(),
        Publication::Create,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    )?;
    fs::rename(&folder, &moved)?;
    fs::create_dir(&folder)?;

    assert_eq!(prepared.commit()?.get(), 1);
    assert_eq!(fs::read_dir(folder)?.count(), 0);
    let saved = moved.join("saved");
    assert_eq!(fs::read(&saved)?, b"complete");
    assert_eq!(fs::metadata(saved)?.ino(), opened.metadata()?.ino());
    Ok(())
}

#[test]
fn publication_moves_a_whole_tree_as_one_entry() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = Arc::new(File::open(root.path())?);
    let (staged, opened) = staged_file(&parent)?;
    let tree = staged.wrap("file".as_ref(), &|| false)?;
    let prepared = tree.prepare(
        parent,
        "tree".into(),
        Publication::Create,
        DestinationAccess::OwnerOnlyWrite,
        || false,
    )?;

    assert_eq!(prepared.commit()?.get(), 1);
    let saved = root.path().join("tree/file");
    assert_eq!(fs::read(&saved)?, b"complete");
    assert_eq!(fs::metadata(saved)?.ino(), opened.metadata()?.ino());
    Ok(())
}

#[test]
fn the_fallback_moves_a_file_only_when_the_name_is_free() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    let incoming = root.path().join("incoming");
    let saved = root.path().join("saved");
    fs::write(&incoming, b"complete")?;
    let original = File::open(&incoming)?;
    symlink("saved", &saved)?;
    let mut count = PublishedEntries::default();
    let publish_file = |entries: &mut PublishedEntries| {
        publish(
            &parent,
            "incoming".as_ref(),
            &parent,
            "saved".as_ref(),
            entries,
        )
    };

    assert_eq!(
        publish_file(&mut count).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(count.get(), 0);
    assert_eq!(fs::read_link(&saved)?.as_os_str(), "saved");
    fs::remove_file(&saved)?;
    publish_file(&mut count)?;
    assert_eq!(count.get(), 1);
    assert!(!incoming.try_exists()?);
    assert_eq!(fs::read(&saved)?, b"complete");
    assert_eq!(fs::metadata(saved)?.ino(), original.metadata()?.ino());
    Ok(())
}

#[test]
fn a_published_symlink_still_points_to_the_same_relative_name() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    symlink("missing", root.path().join("incoming"))?;
    let mut count = PublishedEntries::default();
    publish(
        &parent,
        OsStr::new("incoming"),
        &parent,
        OsStr::new("saved"),
        &mut count,
    )?;
    assert_eq!(count.get(), 1);
    assert_eq!(
        fs::read_link(root.path().join("saved"))?.as_os_str(),
        "missing"
    );
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

#[test]
fn an_existing_folder_and_its_contents_survive_exclusive_publication() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    let incoming = root.path().join("incoming");
    let saved = root.path().join("saved");
    fs::create_dir(&incoming)?;
    fs::write(incoming.join("leaf"), b"new")?;
    fs::create_dir(&saved)?;
    fs::write(saved.join("leaf"), b"old")?;
    let mut count = PublishedEntries::default();
    let publish_folder = |entries: &mut PublishedEntries| {
        publish(
            &parent,
            OsStr::new("incoming"),
            &parent,
            OsStr::new("saved"),
            entries,
        )
    };
    assert_eq!(
        publish_folder(&mut count).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(count.get(), 0);
    assert_eq!(fs::read(saved.join("leaf"))?, b"old");
    fs::rename(&saved, root.path().join("previous"))?;
    publish_folder(&mut count)?;
    assert_eq!(count.get(), 1);
    assert_eq!(fs::read(saved.join("leaf"))?, b"new");
    assert!(!incoming.try_exists()?);
    Ok(())
}

#[test]
fn a_failed_rename_leaves_no_claim_or_partial_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    for kind in [FileType::RegularFile, FileType::Directory] {
        let claim = Claim::create(&parent, OsStr::new("saved"), kind)?;
        let saved = root.path().join("saved");
        if kind == FileType::RegularFile {
            File::open(&saved).expect_err("An incomplete file was readable");
        }
        let error = claim
            .rename_from(&parent, OsStr::new("missing"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn a_different_entry_at_the_claimed_name_survives() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    let saved = root.path().join("saved");
    let incoming = root.path().join("incoming");
    fs::write(&incoming, b"incoming")?;
    let claim = Claim::create(&parent, OsStr::new("saved"), FileType::RegularFile)?;
    fs::remove_file(&saved)?;
    symlink("other", &saved)?;

    let error = claim
        .rename_from(&parent, OsStr::new("incoming"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read_link(&saved)?.as_os_str(), "other");
    assert_eq!(fs::read(&incoming)?, b"incoming");
    Ok(())
}

#[test]
fn a_new_child_in_the_claimed_directory_survives() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    let saved = root.path().join("saved");
    let incoming = root.path().join("incoming");
    fs::create_dir(&incoming)?;
    fs::write(incoming.join("file"), b"incoming")?;
    let claim = Claim::create(&parent, OsStr::new("saved"), FileType::Directory)?;
    fs::write(saved.join("local"), b"local")?;

    let error = claim
        .rename_from(&parent, OsStr::new("incoming"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DirectoryNotEmpty);
    assert_eq!(fs::read(saved.join("local"))?, b"local");
    assert_eq!(fs::read(incoming.join("file"))?, b"incoming");
    Ok(())
}

#[test]
fn a_directory_that_replaces_the_claim_is_not_overwritten() -> Result<()> {
    let root = tempfile::tempdir()?;
    let parent = File::open(root.path())?;
    let saved = root.path().join("saved");
    let incoming = root.path().join("incoming");
    fs::create_dir(&incoming)?;
    fs::write(incoming.join("file"), b"incoming")?;
    let claim = Claim::create(&parent, OsStr::new("saved"), FileType::Directory)?;
    fs::rename(&saved, root.path().join("moved"))?;
    fs::create_dir(&saved)?;
    let replacement = fs::metadata(&saved)?.ino();

    let error = claim
        .rename_from(&parent, OsStr::new("incoming"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::metadata(&saved)?.ino(), replacement);
    assert_eq!(fs::read_dir(saved)?.count(), 0);
    assert_eq!(fs::read(incoming.join("file"))?, b"incoming");
    Ok(())
}
