use super::links::LinkTarget;
use super::metadata::UnixMode;
use super::{
    ArchivePolicy, ArchiveSize, Contents, FileMetadata, Identity, check_active, checked_entry,
    file_type, open_entry, open_ordinary, size_limit,
};
use rustix::fs::{self as unix, FileType};
use std::ffi::OsStr;
use std::fs::{File as SourceEntry, File, Metadata};
use std::io::{self, Error, ErrorKind, Result};
use std::os::fd::AsFd as _;
use std::path::Path;
mod pack;
mod plan;
#[cfg(test)]
mod tests;

use plan::{Member, Plan};

/// Byte limits for the two source kinds.
#[derive(Clone, Copy)]
pub struct SourceLimits {
    /// Maximum size of a regular file.
    pub file: u64,
    /// Maximum size of a directory archive, including headers and padding.
    pub tree: u64,
}

/// A source cannot be opened as the requested kind or size.
#[derive(Debug, thiserror::Error)]
pub enum SourceRejection {
    /// The source is neither an ordinary file nor a directory.
    #[error("Choose a regular file or directory. For a symbolic link, select its target directly")]
    Kind,
    /// The source is a directory, but recursive mode is off.
    #[error("Choose a regular file or use recursive mode for a directory")]
    Directory,
    /// The size exceeds the regular file limit.
    #[error("The file exceeds the {} limit", size_limit(*.0))]
    FileSize(u64),
    /// The size of the directory archive exceeds the tree limit.
    #[error("The folder archive exceeds the {} limit", size_limit(*.0))]
    TreeSize(u64),
}

impl From<SourceRejection> for Error {
    fn from(cause: SourceRejection) -> Self {
        Self::new(ErrorKind::InvalidData, cause)
    }
}

/// A checked file or folder. File contents are read only when the transfer starts.
#[derive(Debug)]
pub enum Source {
    /// Read the open file up to the admitted length.
    File(SourceFile),
    /// Pack entries from the checked directory handle.
    Directory(FolderSource),
}

impl Source {
    /// Length announced in the transfer header, including any archive overhead.
    #[must_use]
    pub const fn size(&self) -> u64 {
        match self {
            Self::File(file) => file.size,
            Self::Directory(folder) => folder.size.bytes(),
        }
    }

    /// File metadata or the policy used for the entire folder.
    #[must_use]
    pub const fn contents(&self) -> Contents {
        match self {
            Self::File(file) => Contents::File(file.metadata),
            Self::Directory(folder) => Contents::Directory(folder.policy),
        }
    }
}

/// An open file with its metadata at admission.
#[derive(Debug)]
pub struct SourceFile {
    file: File,
    size: u64,
    policy: ArchivePolicy,
    metadata: Option<FileMetadata>,
}

impl SourceFile {
    /// Copies stop at the announced size. Strict reads probe for one extra byte.
    #[must_use]
    pub fn into_reader(self) -> (File, u64) {
        let limit = if self.policy.accepts_growth() {
            self.size
        } else {
            self.size.saturating_add(1)
        };
        (self.file, limit)
    }
}

/// A folder measured before any payload is sent.
#[derive(Debug)]
pub struct FolderSource {
    directory: Directory,
    entries: Vec<Member>,
    policy: ArchivePolicy,
    size: ArchiveSize,
}

impl FolderSource {
    /// Write a complete archive of the advertised size without a temporary file.
    ///
    /// # Errors
    /// Fails if a listed entry is missing, short or no longer valid, if the copy
    /// is canceled or if the destination cannot accept the archive.
    pub fn write_to(self, writer: impl io::Write, canceled: impl Fn() -> bool) -> Result<()> {
        pack::write(&self, writer, &canceled)
    }
}

/// Open a regular file without following links.
///
/// # Errors
/// Fails if the path is a directory, a link, over the limit or inaccessible.
pub fn open_file(path: &Path, limit: u64) -> Result<File> {
    let Source::File(source) = open(path, false, limit, || false)? else {
        return Err(SourceRejection::Directory.into());
    };
    Ok(source.file)
}

/// Inspect a file or measure a directory without following links.
///
/// # Errors
/// Fails on cancellation, unsupported entries or exceeded limits.
pub fn open(
    path: &Path,
    recursive: bool,
    limit: u64,
    canceled: impl Fn() -> bool,
) -> Result<Source> {
    let file = open_entry(unix::CWD, path.components().as_path())?;
    prepare(
        file,
        recursive,
        SourceLimits {
            file: limit,
            tree: limit,
        },
        ArchivePolicy::Plain,
        &canceled,
    )
}

/// Open an absolute file or directory with checked parent directories.
/// On Unix, ordinary copies follow a symbolic link in the last component.
///
/// # Errors
/// Fails on cancellation, unsafe paths, unsupported entries, exceeded limits or external links
/// without consent.
pub fn open_checked(
    path: &Path,
    recursive: bool,
    limits: SourceLimits,
    policy: ArchivePolicy,
    canceled: impl Fn() -> bool,
) -> Result<Source> {
    check_active(&canceled)?;
    let entry = open_checked_source(path, policy)?;
    prepare(entry, recursive, limits, policy, &canceled)
}

/// Check a copy source and measure its payload without reading file contents or writing an archive.
///
/// # Errors
/// Fails on cancellation, unsafe paths, unsupported entries, exceeded limits or external links
/// without consent.
pub fn check_copy_source(
    path: &Path,
    recursive: bool,
    limits: SourceLimits,
    policy: ArchivePolicy,
    canceled: impl Fn() -> bool,
) -> Result<u64> {
    Ok(open_checked(path, recursive, limits, policy, canceled)?.size())
}

fn open_checked_source(path: &Path, policy: ArchivePolicy) -> Result<File> {
    let (parent, name) = checked_entry(path)?;
    let kind = file_type(parent.as_fd(), name)?;
    if kind == FileType::Symlink && matches!(policy, ArchivePolicy::Copy(..)) {
        let target = path.canonicalize()?;
        let (parent, name) = checked_entry(&target)?;
        open_entry(parent.as_fd(), name)
    } else {
        open_ordinary(parent.as_fd(), name, kind)
    }
}

fn regular(file: File, metadata: &Metadata, limit: u64, policy: ArchivePolicy) -> Result<Source> {
    let size = metadata.len();
    if size > limit {
        return Err(SourceRejection::FileSize(limit).into());
    }
    Ok(Source::File(SourceFile {
        file,
        size,
        policy,
        metadata: policy.file_metadata().capture(metadata)?,
    }))
}

#[derive(Debug)]
struct Directory {
    file: File,
    mode: UnixMode,
}

fn prepare(
    entry: SourceEntry,
    recursive: bool,
    limits: SourceLimits,
    policy: ArchivePolicy,
    canceled: &dyn Fn() -> bool,
) -> Result<Source> {
    let directory = {
        let metadata = entry.metadata()?;
        if metadata.is_file() {
            return regular(entry, &metadata, limits.file, policy);
        }
        if !metadata.is_dir() {
            return Err(SourceRejection::Kind.into());
        }
        Directory {
            file: entry,
            mode: UnixMode::capture(&metadata),
        }
    };
    if !recursive {
        return Err(SourceRejection::Directory.into());
    }
    Plan::measure(directory, limits.tree, policy, canceled).map(Source::Directory)
}

enum Opened {
    File(SourceFile, Identity),
    Directory(Directory),
    Link(LinkTarget),
    Skip,
}

impl Opened {
    fn regular(file: File, metadata: &Metadata, policy: ArchivePolicy) -> Result<Self> {
        Ok(Self::File(
            SourceFile {
                file,
                size: metadata.len(),
                policy,
                metadata: policy.member_metadata().capture(metadata)?,
            },
            Identity::of(metadata),
        ))
    }

    fn child(parent: &Directory, name: &OsStr, policy: ArchivePolicy) -> Result<Self> {
        let directory = parent.file.as_fd();
        let kind = file_type(directory, name.as_ref())?;
        if policy.links().is_some() {
            match kind {
                FileType::Symlink => {
                    let text = unix::readlinkat(directory, name, Vec::new())?;
                    return LinkTarget::parse(text.to_bytes()).map(Self::Link);
                }
                FileType::Fifo
                | FileType::Socket
                | FileType::CharacterDevice
                | FileType::BlockDevice => return Ok(Self::Skip),
                _ => {}
            }
        }
        let file = open_ordinary(directory, name.as_ref(), kind)?;
        let metadata = file.metadata()?;
        if metadata.is_dir() {
            Ok(Self::Directory(Directory {
                file,
                mode: UnixMode::capture(&metadata),
            }))
        } else if metadata.is_file() {
            Self::regular(file, &metadata, policy)
        } else {
            Err(SourceRejection::Kind.into())
        }
    }
}
