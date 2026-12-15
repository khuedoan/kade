use super::unix::{self, create_child, publish};
use super::{Directory, PublishedEntries, Rename, StageRecord, Staged, TreeEntry};
use crate::transfer::archive::unpack_at;
#[cfg(target_os = "macos")]
use crate::transfer::darwin;
use crate::transfer::{
    ArchivePolicy, ArchiveSize, DanglingLinks, DeferredModes, FileMetadata, TreeUsage,
    check_active, invalid, metadata,
};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;

pub(super) const STAGE_SUFFIX_LEN: usize = 16;

fn create_stage<T>(prefix: &str, mut create: impl FnMut(&str) -> io::Result<T>) -> io::Result<T> {
    tempfile::Builder::new()
        .prefix(prefix)
        .rand_bytes(STAGE_SUFFIX_LEN)
        .disable_cleanup(true)
        .make(|candidate| {
            let name = candidate
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or(ErrorKind::InvalidInput)?;
            create(name)
        })
        .map(tempfile::NamedTempFile::into_file)
}

const FILE: &str = "payload";
const FOLDER: &str = "contents";
const PRIVATE: &str = "private";

/// Storage for one incoming entry. The last item removes the temporary directory.
pub struct Stage {
    root: Arc<StageDirectory>,
    item: Option<String>,
}

pub(super) struct StageDirectory {
    scratch: unix::Scratch,
    pub(super) lease: Option<File>,
    pub(super) record: Option<Arc<dyn StageRecord>>,
}

impl StageDirectory {
    pub(super) fn create(parent: &Arc<Directory>, prefix: &str) -> io::Result<Self> {
        create_stage(prefix, |name| {
            Ok(Self {
                scratch: unix::Scratch::create(parent, OsStr::new(name))?,
                lease: None,
                record: None,
            })
        })
    }

    pub(super) const fn directory(&self) -> &Directory {
        self.scratch.directory()
    }

    pub(super) fn name(&self) -> &OsStr {
        self.scratch.name()
    }
}

impl Drop for StageDirectory {
    fn drop(&mut self) {
        let cleanup = self.scratch.remove_stage(self.lease.take());
        if let Err(error) = cleanup
            && let Some(record) = &self.record
        {
            record.cleanup_failed(error);
        }
    }
}

impl Stage {
    /// Create a private stage below an open destination directory.
    ///
    /// # Errors
    /// Returns a filesystem error if the parent cannot hold a stage.
    pub fn create(parent: &Arc<Directory>, prefix: &str) -> io::Result<Self> {
        StageDirectory::create(parent, prefix).map(Self::from_directory)
    }

    pub(super) fn from_directory(root: StageDirectory) -> Self {
        Self {
            root: Arc::new(root),
            item: None,
        }
    }

    /// Stage one batch item in this directory. Use a different index for each item.
    /// The directory and its lease stay live until the last item finishes cleanup.
    #[must_use]
    pub fn batch_item(&self, index: usize) -> Self {
        Self {
            root: Arc::clone(&self.root),
            item: Some(format!("item-{index}")),
        }
    }

    fn entry_name(&self, default: &'static str) -> &str {
        self.item.as_deref().unwrap_or(default)
    }

    /// Return the random name of the stage directory.
    #[must_use]
    pub fn name(&self) -> &OsStr {
        self.root.name()
    }

    /// Open a new payload to receive bytes.
    ///
    /// # Errors
    /// Fails if the payload cannot be created.
    pub fn payload(&self) -> io::Result<File> {
        self.root.scratch.payload(self.entry_name(FILE))
    }

    /// Claim a name in the stage using the destination filesystem's name rules.
    ///
    /// # Errors
    /// Fails if the name aliases an earlier claim or cannot be created.
    pub fn reserve(&self, name: &OsStr) -> io::Result<()> {
        use rustix::fs::{self, Mode, OFlags};

        #[cfg(target_os = "macos")]
        darwin::check_companion(self.root.directory(), name)?;
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
        fs::openat(self.root.directory(), name, flags, Mode::RUSR | Mode::WUSR)?;
        Ok(())
    }

    /// Apply regular file attributes and sync the completed payload.
    ///
    /// # Errors
    /// Fails on a size, metadata or sync error, or cancellation.
    pub fn finish_file(
        self: Arc<Self>,
        file: File,
        attributes: Option<FileMetadata>,
        limit: u64,
        canceled: impl Fn() -> bool,
    ) -> io::Result<Staged> {
        check_active(&canceled)?;
        if file.metadata()?.len() > limit {
            return Err(invalid("Staged payload exceeds the copy limit"));
        }
        metadata::finish(&file, attributes)?;
        Ok(Staged {
            entry: TreeEntry::File(file),
            name: self.entry_name(FILE).into(),
            modes: DeferredModes::with_preservation(
                attributes.is_some_and(FileMetadata::preserves_mode),
            ),
            stage: Arc::clone(&self.root),
            usage: TreeUsage::default(),
            dangling: DanglingLinks::default(),
        })
    }

    #[cfg(test)]
    pub(in crate::transfer) fn extract_bytes(
        self: Arc<Self>,
        bytes: &[u8],
        policy: ArchivePolicy,
        limit: u64,
    ) -> io::Result<Staged> {
        let size = ArchiveSize::try_new(bytes.len() as u64, limit)?;
        self.extract(bytes, size, policy, || false)
    }

    /// Read a directory directly into the private stage.
    ///
    /// # Errors
    /// Rejects invalid archives, canceled transfers and I/O errors before publication.
    pub fn extract(
        self: Arc<Self>,
        reader: impl io::Read,
        size: ArchiveSize,
        policy: ArchivePolicy,
        canceled: impl Fn() -> bool,
    ) -> io::Result<Staged> {
        check_active(&canceled)?;
        let name = self.entry_name(FOLDER);
        let tree = unpack_at(
            reader,
            self.root.directory(),
            Path::new(name),
            size,
            policy,
            canceled,
        )?;
        Ok(Staged {
            entry: TreeEntry::Directory(tree.directory),
            name: name.into(),
            modes: tree.modes,
            stage: Arc::clone(&self.root),
            usage: tree.usage,
            dangling: tree.dangling,
        })
    }
}

/// Combined entry and path limits for the staged trees in one copy batch.
#[derive(Default)]
pub struct TreeBudget(TreeUsage);

impl TreeBudget {
    /// Reserve space for this staged item's entries before keeping it in a batch.
    ///
    /// # Errors
    /// Returns an error when the trees exceed the combined entry or path limit.
    pub fn reserve(&mut self, staged: &Staged) -> io::Result<()> {
        self.0.reserve(&staged.usage)
    }
}

impl Staged {
    /// Put the payload in a private directory that can be published as one entry.
    ///
    /// # Errors
    /// Fails on cancellation or if staging the private directory or payload fails.
    pub fn wrap(self, name: &OsStr, canceled: &impl Fn() -> bool) -> io::Result<Self> {
        self.modes
            .apply(self.stage.directory(), Path::new(&self.name), canceled)?;
        let directory = create_child(self.stage.directory(), OsStr::new(PRIVATE))?;
        publish(
            self.stage.directory(),
            &self.name,
            &directory,
            name,
            Rename::Create {
                published: &mut PublishedEntries::default(),
                directory: None,
            },
        )?;
        Ok(Self {
            entry: TreeEntry::Directory(directory),
            name: PRIVATE.into(),
            modes: DeferredModes::with_preservation(false),
            stage: self.stage,
            usage: self.usage,
            dangling: DanglingLinks::default(),
        })
    }
}

/// Check payload space on the open destination when the volume reports it.
///
/// # Errors
/// Returns `StorageFull` when the current account has too little free space.
/// This check does not reserve space or include extraction overhead.
pub fn check_space(directory: &Directory, bytes: u64) -> io::Result<()> {
    let available = unix::available_bytes(directory);
    if available.is_some_and(|free| bytes > free) {
        return Err(io::Error::new(
            ErrorKind::StorageFull,
            "Not enough free space for this copy",
        ));
    }
    Ok(())
}

/// Check the filesystem identity of two open directories.
///
/// # Errors
/// Returns a filesystem error when identity information is unavailable.
pub fn same_directory(left: &Directory, right: &Directory) -> io::Result<bool> {
    Ok(unix::identity(left)? == unix::identity(right)?)
}

/// An ordinary destination entry.
pub enum EntryType {
    /// Regular file.
    File,
    /// Ordinary directory.
    Directory,
}

/// Inspect an ordinary entry without following links.
///
/// # Errors
/// Fails on a link, unsupported entry or inaccessible destination.
pub fn existing(directory: &Directory, name: &OsStr) -> io::Result<Option<EntryType>> {
    unix::existing(directory, name)
}

#[cfg(test)]
mod tests {
    use super::create_stage;
    use std::{fs, io};

    #[test]
    fn batch_items_keep_their_bytes_and_directory_until_publication() -> anyhow::Result<()> {
        use super::Stage;
        use crate::transfer::merge::{BatchCommit, DestinationAccess, Publication};
        use std::io::Write as _;
        use std::sync::Arc;

        let temp = tempfile::tempdir()?;
        let parent = Arc::new(fs::File::open(temp.path())?);
        let stage = Stage::create(&parent, ".copy-")?;
        let path = temp.path().join(stage.name());
        let prepare = |index, name: &str, bytes: &[u8]| {
            let item = Arc::new(stage.batch_item(index));
            let mut file = item.payload()?;
            file.write_all(bytes)?;
            item.finish_file(file, None, 64, || false)?.prepare(
                Arc::clone(&parent),
                name.into(),
                Publication::Create,
                DestinationAccess::OwnerOnlyWrite,
                || false,
            )
        };
        let first = prepare(0, "first", b"one")?;
        let last = prepare(1, "last", b"two")?;
        let occupied = stage.batch_item(0).payload().unwrap_err();
        assert_eq!(occupied.kind(), io::ErrorKind::AlreadyExists);
        drop(stage);

        let mut batch = BatchCommit::default();
        batch.publish(first)?;
        assert_eq!(fs::read(temp.path().join("first"))?, b"one");
        assert!(path.is_dir());
        assert!(!temp.path().join("last").try_exists()?);

        batch.publish(last)?;
        assert_eq!(batch.published().get(), 2);
        assert_eq!(fs::read(temp.path().join("last"))?, b"two");
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn a_stage_retries_a_taken_name_without_replacing_it() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let mut occupied = None;
        let chosen = create_stage(".kade-copy-", |name| {
            let path = parent.path().join(name);
            if occupied.is_none() {
                fs::write(&path, b"original")?;
                occupied = Some(path.clone());
            }
            fs::create_dir(&path)?;
            Ok(path)
        })?;
        assert_eq!(fs::read(occupied.unwrap())?, b"original");
        assert!(chosen.is_dir());
        assert_eq!(chosen.parent(), Some(parent.path()));
        Ok(())
    }
}
