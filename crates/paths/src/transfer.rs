//! Bounded directory transfers with symbolic link data for Unix copies.

use crate::directories::valid_entry;
use rustix::fs::{self as unix, AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
#[cfg(test)]
use std::io::Seek as _;
use std::io::{Error, ErrorKind, Read, Result};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path;
use std::path::{Component, Path, PathBuf};

mod archive;
pub use archive::unpack;

/// Reconcile existing transfer destinations.
pub mod merge;

#[cfg(target_os = "macos")]
mod darwin;
mod links;
use links::DanglingLinks;
mod metadata;
use metadata::DeferredModes;
pub use metadata::{ArchivePolicy, Contents, FileMetadata, LinkPolicy, MetadataPolicy};
mod source;
pub use source::{
    FolderSource, Source, SourceFile, SourceLimits, SourceRejection, check_copy_source, open,
    open_checked, open_file,
};

/// Maximum entries across the directories in one copy batch.
pub const MAX_ENTRIES: usize = 131_072;
const MAX_TREE_PATH_BYTES: usize = 32 * 1024 * 1024;
/// Maximum number of components below the root of a transferred directory.
pub const MAX_DEPTH: usize = 96;
const MAX_PATH_BYTES: usize = 4096;
const TAR_BLOCK: usize = 512;
const TAR_END: u64 = 2 * TAR_BLOCK as u64;

const fn padded(size: u64) -> Option<u64> {
    size.checked_next_multiple_of(TAR_BLOCK as u64)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Identity(u64, u64);

impl Identity {
    fn of(metadata: &Metadata) -> Self {
        Self(metadata.dev(), metadata.ino())
    }
}

#[derive(Default)]
struct TreeUsage {
    entries: usize,
    path_bytes: usize,
}

impl TreeUsage {
    fn add(&mut self, path: &Path, policy: ArchivePolicy) -> Result<()> {
        validate(path, policy)?;
        self.reserve(&Self {
            entries: 1,
            path_bytes: path.as_os_str().len(),
        })
    }

    fn reserve(&mut self, extra: &Self) -> Result<()> {
        let entries = self.entries + extra.entries;
        let path_bytes = self.path_bytes + extra.path_bytes;
        if entries > MAX_ENTRIES {
            return Err(invalid("The copy exceeds the 131,072 folder entry limit"));
        }
        if path_bytes > MAX_TREE_PATH_BYTES {
            return Err(invalid("The copy exceeds the 32 MiB folder path limit"));
        }
        *self = Self {
            entries,
            path_bytes,
        };
        Ok(())
    }
}

fn size_limit(limit: u64) -> String {
    const GIB: u64 = 1024 * 1024 * 1024;
    if limit > 0 && limit.is_multiple_of(GIB) {
        format!("{} GiB", limit / GIB)
    } else {
        format!("{limit} bytes")
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, reason)
}

/// A copy stopped because a path or a change needs a different user choice.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CopyIssue {
    /// A directory in a selected path is a symbolic link.
    #[error("A parent directory is a symbolic link")]
    LinkedParent,
    /// A group that includes the receiving account can write the entry.
    #[error("This destination permits group writes")]
    GroupWritable,
    /// A regular file differs from the source.
    #[error("The destination contents differ")]
    DifferentFile,
    /// An entry inside a directory differs from the source.
    #[error("The destination contents differ")]
    DifferentMember,
}

impl CopyIssue {
    /// Find the original issue without removing the failing entry from the error.
    #[must_use]
    pub fn find(mut error: &Error) -> Option<Self> {
        loop {
            let cause = error.get_ref()?;
            if let Some(issue) = cause.downcast_ref::<Self>() {
                return Some(*issue);
            }
            error = &cause.downcast_ref::<EntryError>()?.cause;
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Folder entry {path:?}. {cause}")]
struct EntryError {
    path: PathBuf,
    cause: Error,
}

fn at_entry(path: &Path, cause: Error) -> Error {
    if path.as_os_str().is_empty() {
        return cause;
    }
    Error::new(
        cause.kind(),
        EntryError {
            path: path.to_owned(),
            cause,
        },
    )
}

fn valid_member(name: &str, policy: ArchivePolicy) -> bool {
    if policy != ArchivePolicy::Plain {
        return name.len() <= 255 && !name.contains('\0');
    }
    valid_entry(name) && !name.contains('\\')
}

/// Whether a copy diagnostic must escape this character before terminal display.
#[must_use]
pub const fn display_control(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn validate(path: &Path, policy: ArchivePolicy) -> Result<()> {
    if path.as_os_str().len() > MAX_PATH_BYTES {
        return Err(invalid("Folder entry path exceeds the 4,096-byte limit"));
    }
    if !(1..=MAX_DEPTH).contains(&path.components().count()) {
        return Err(invalid("Invalid folder depth"));
    }

    for component in path.components() {
        let Component::Normal(name) = component else {
            return Err(invalid("Expected a relative folder entry"));
        };
        if !name.to_str().is_some_and(|name| valid_member(name, policy)) {
            return Err(invalid("Invalid folder entry"));
        }
    }

    Ok(())
}

fn check_active(canceled: &dyn Fn() -> bool) -> Result<()> {
    if canceled() {
        return Err(Error::other("Transfer canceled"));
    }
    Ok(())
}

struct CheckedReader<'a, R> {
    reader: R,
    canceled: &'a dyn Fn() -> bool,
}

impl<R: Read> Read for CheckedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        check_active(self.canceled)?;
        self.reader.read(buf)
    }
}

fn tree_names(directory: &impl AsFd) -> Result<impl Iterator<Item = Result<OsString>>> {
    #[cfg(target_os = "macos")]
    let names = darwin::Names::new(directory.as_fd());
    Ok(Dir::read_from(directory)?.filter_map(move |entry| {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return Some(Err(error.into())),
        };
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            return None;
        }
        #[cfg(target_os = "macos")]
        let name = names.member(name)?;
        Some(Ok(OsStr::from_bytes(name.to_bytes()).to_owned()))
    }))
}

fn open_entry(directory: BorrowedFd<'_>, name: &Path) -> Result<File> {
    open_ordinary(directory, name, file_type(directory, name)?)
}

fn file_type(directory: BorrowedFd<'_>, name: &Path) -> Result<FileType> {
    let stat = unix::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(FileType::from_raw_mode(stat.st_mode))
}

fn open_ordinary(directory: BorrowedFd<'_>, name: &Path, kind: FileType) -> Result<File> {
    if !matches!(kind, FileType::RegularFile | FileType::Directory) {
        return Err(SourceRejection::Kind.into());
    }
    let flags =
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    Ok(File::from(unix::openat(
        directory,
        name,
        flags,
        Mode::empty(),
    )?))
}

#[cfg(test)]
impl Source {
    fn archive_bytes(self) -> Result<Vec<u8>> {
        let Self::Directory(folder) = self else {
            return Err(invalid("Expected a folder in the test fixture"));
        };
        let mut bytes = Vec::new();
        folder.write_to(&mut bytes, || false)?;
        Ok(bytes)
    }

    fn archive(self) -> Result<File> {
        use std::io::Write as _;
        let mut file = tempfile::tempfile()?;
        file.write_all(&self.archive_bytes()?)?;
        file.rewind()?;
        Ok(file)
    }
}

/// Open an absolute directory without following symbolic links in its components.
///
/// # Errors
/// Rejects relative paths, parent components, links and non-directories.
pub fn open_directory(path: &Path) -> Result<File> {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(invalid("Expected an absolute directory"));
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let mut directory = unix::open("/", flags, Mode::empty())?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(invalid("Expected a directory name"));
        };
        directory = match unix::openat(&directory, name, flags, Mode::empty()) {
            Ok(next) => next,
            Err(errno @ (Errno::NOTDIR | Errno::LOOP))
                if matches!(
                    file_type(directory.as_fd(), Path::new(name)),
                    Ok(FileType::Symlink)
                ) =>
            {
                return Err(Error::new(
                    Error::from(errno).kind(),
                    CopyIssue::LinkedParent,
                ));
            }
            Err(errno) => return Err(errno.into()),
        };
    }
    Ok(File::from(directory))
}

/// Resolve only the parent of a user-selected copy path. Keep the final name for checked opening.
///
/// # Errors
/// Rejects paths without a final name and parents that cannot be resolved.
pub fn resolve_copy_parent(path: &Path) -> Result<PathBuf> {
    let path = path::absolute(path)?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Expected a file or directory name"))?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Expected a parent directory"))?;
    Ok(parent.canonicalize()?.join(name))
}

/// Open a copy directory, including standard macOS system aliases.
///
/// # Errors
/// Rejects relative paths, parent components, user links and non-directories.
pub fn open_copy_directory(path: &Path) -> Result<File> {
    #[cfg(target_os = "macos")]
    for (alias, directory) in [
        ("/tmp", "/private/tmp"),
        ("/var", "/private/var"),
        ("/etc", "/private/etc"),
    ] {
        if let Ok(suffix) = path.strip_prefix(alias) {
            return open_directory(&Path::new(directory).join(suffix));
        }
    }
    open_directory(path)
}

fn checked_entry(path: &Path) -> Result<(File, &Path)> {
    let parent = path.parent().ok_or_else(|| invalid("Missing directory"))?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Missing file name"))?;
    Ok((open_copy_directory(parent)?, Path::new(name)))
}

fn member_parent<'a>(root: &File, path: &'a Path) -> Result<(File, &'a OsStr)> {
    let mut components = path.components();
    let name = components
        .next_back()
        .ok_or_else(|| invalid("Missing folder entry"))?;
    let mut parent = root.try_clone()?;
    for component in components {
        parent = merge::open_child(&parent, component.as_os_str())?;
    }
    Ok((parent, name.as_os_str()))
}

/// The exact length of a folder archive, including both zero trailer blocks.
#[derive(Clone, Copy, Debug)]
pub struct ArchiveSize(u64);

impl ArchiveSize {
    /// Check the declared length before creating the staging directory.
    ///
    /// # Errors
    /// Returns an error for a missing trailer, misaligned length or size over the limit.
    pub fn try_new(bytes: u64, limit: u64) -> Result<Self> {
        if bytes > limit || bytes < TAR_END || !bytes.is_multiple_of(TAR_BLOCK as u64) {
            return Err(invalid("Invalid folder size"));
        }
        Ok(Self(bytes))
    }

    /// Total number of bytes in the archive.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        self.0
    }

    const fn body_end(self) -> u64 {
        self.0 - TAR_END
    }
}

#[cfg(test)]
mod tests;
