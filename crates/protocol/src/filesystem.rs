//! Names, sizes and wire fields for file requests and previews.

use std::fmt;
use thiserror::Error;

/// Reason a transfer cannot start.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum TransferError {
    /// A copy name is not one safe UTF-8 path component.
    #[error("Use one UTF-8 file name of at most 255 bytes, without slash, NUL, or dot components")]
    Name,
    /// The path is not valid for this file operation.
    #[error("Invalid host file path")]
    Path,
    /// The sender or receiver rejected the declared size.
    #[error("{0}")]
    Size(TransferLimit),
    /// The archive byte count cannot contain a complete tar stream.
    #[error("Invalid folder archive length")]
    ArchiveLength,
    /// The combined payloads exceed the copy batch byte limit.
    #[error("The copy batch exceeds the {limit} GiB limit", limit = CopyBudget::GIB)]
    BatchBytes,
    /// The declared batch count or target kind is invalid.
    #[error("Invalid upload batch")]
    Batch,
    /// A file header requests permissions outside the copy policy.
    #[error("Invalid file metadata")]
    Metadata,
    /// Replacement requires a regular file on both sides.
    #[error("Replacement requires a regular file")]
    Replace,
    /// The publisher sent an invalid publication failure.
    #[error("Invalid Kade publication reply")]
    PublicationReply,
}

/// Maximum file size the host can send for an inline media preview.
pub const MAX_MEDIA_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of suggestions for one path search.
pub const MAX_FILE_CANDIDATES: usize = 128;

/// Stage and publish a batch of files or folders.
pub const UPLOAD_SERVICE: u8 = 25;
/// Retrieve a regular file or an explicitly requested directory.
pub const DOWNLOAD_SERVICE: u8 = 22;
/// Retrieve a file for preview without the copy protocol.
pub const PREVIEW_SERVICE: u8 = 6;
/// Select existing host paths with a wildcard pattern.
pub const FILE_SELECTION_SERVICE: u8 = 19;
/// Check a copy source and return its payload size without sending the payload.
pub const DOWNLOAD_CHECK_SERVICE: u8 = 24;
/// Select source names with exact bracket names before wildcard matches.
pub const BRACKET_SELECTION_SERVICE: u8 = 26;
/// The bracket selection service returned one exact path.
pub const EXACT_SELECTION_REPLY: u8 = 2;

/// Stable identity of one source in a private copy.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CopyKey(pub [u8; 32]);
/// Maximum number of sources in a copy batch.
pub const MAX_BATCH_ITEMS: usize = 2048;
/// Maximum byte count of a wildcard selection reply.
pub const MAX_SELECTION_REPLY: usize = 3 + MAX_BATCH_ITEMS * (2 + MAX_HOST_PATH);
/// File name limit in UTF-8 bytes.
const MAX_FILE_NAME: usize = 255;
/// Longest absolute host path, in bytes.
pub const MAX_HOST_PATH: usize = 4096;
/// Maximum length of an upload receipt or error.
pub const MAX_RECEIPT: usize = 4096;

/// One file or folder name in the copy protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyName<'a>(&'a str);

impl<'a> CopyName<'a> {
    /// Validate one component before appending it to a destination.
    ///
    /// # Errors
    /// Rejects empty, oversized or unsafe names.
    pub fn parse(name: &'a str) -> Result<Self, TransferError> {
        if name.len() > MAX_FILE_NAME || !valid_copy_component(name) || name.contains('/') {
            return Err(TransferError::Name);
        }
        Ok(Self(name))
    }

    /// Get the last component of a slash-separated copy source.
    ///
    /// # Errors
    /// Rejects a missing or invalid last component.
    pub fn from_source_path(path: &'a str) -> Result<Self, TransferError> {
        let name = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        Self::parse(name)
    }

    /// The original name, without escaping or normalization.
    #[must_use]
    pub const fn as_str(self) -> &'a str {
        self.0
    }
}

/// Byte limit for an individual payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferLimit {
    /// One streamed regular file.
    File,
    /// One streamed tar archive, including all headers and padding.
    Tree,
    /// One in-memory upload.
    Clipboard,
    /// One inline media preview.
    Preview,
}

impl TransferLimit {
    /// The largest accepted byte count.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::File | Self::Tree => CopyBudget::BYTES,
            Self::Clipboard => 64 * 1024 * 1024,
            Self::Preview => MAX_MEDIA_PREVIEW_BYTES as u64,
        }
    }

    /// Check a declared payload byte count before reading or writing contents.
    ///
    /// # Errors
    /// Rejects oversized payloads and misaligned or undersized tar archives.
    pub const fn validate(self, size: u64) -> Result<(), TransferError> {
        if size > self.bytes() {
            return Err(TransferError::Size(self));
        }
        if matches!(self, Self::Tree) && (size < 1024 || !size.is_multiple_of(512)) {
            return Err(TransferError::ArchiveLength);
        }
        Ok(())
    }
}

impl fmt::Display for TransferLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::File => "file",
            Self::Tree => "folder archive",
            Self::Clipboard => {
                return f.write_str("The clipboard file exceeds the 64 MiB upload limit");
            }
            Self::Preview => return f.write_str("The file is too large to preview"),
        };
        write!(
            f,
            "The {kind} exceeds the {} GiB copy limit",
            CopyBudget::GIB
        )
    }
}

/// Remaining payload bytes in one copy batch.
#[derive(Clone, Copy)]
pub struct CopyBudget(u64);

impl Default for CopyBudget {
    fn default() -> Self {
        Self(Self::BYTES)
    }
}

impl CopyBudget {
    const GIB: u64 = 16;
    const BYTES: u64 = Self::GIB * 1024 * 1024 * 1024;

    /// Payload bytes accepted so far, including archive headers and padding.
    #[must_use]
    pub const fn reserved_bytes(self) -> u64 {
        Self::BYTES - self.0
    }

    /// Charge one payload against the batch before receiving or sending it.
    ///
    /// # Errors
    /// Rejects an item that would exceed the total byte limit.
    pub const fn reserve(&mut self, size: u64) -> Result<(), TransferError> {
        let Some(remaining) = self.0.checked_sub(size) else {
            return Err(TransferError::BatchBytes);
        };
        self.0 = remaining;
        Ok(())
    }
}

/// Check a download path before sending or opening it.
///
/// # Errors
/// Rejects relative paths, control characters and oversized paths.
pub fn host_path(path: &str) -> Result<&[u8], TransferError> {
    if !path.starts_with('/') || path.len() > MAX_HOST_PATH || path.chars().any(char::is_control) {
        return Err(TransferError::Path);
    }
    Ok(path.as_bytes())
}

/// Validate a normalized, absolute path for a named write or wildcard selection.
///
/// # Errors
/// Rejects ambiguous paths, including empty and dot components.
pub fn copy_path(path: &str) -> Result<&str, TransferError> {
    let relative = path.strip_prefix('/').ok_or(TransferError::Path)?;
    check_copy_path(path, relative)?;
    Ok(path)
}

fn valid_copy_component(component: &str) -> bool {
    !matches!(component, "" | "." | "..") && !component.contains('\0')
}

fn check_copy_path(path: &str, relative: &str) -> Result<(), TransferError> {
    if path.len() > MAX_HOST_PATH || !relative.split('/').all(valid_copy_component) {
        return Err(TransferError::Path);
    }
    Ok(())
}

/// A copy request names a path on the publisher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyPath<'a> {
    /// Start at the root of the host file system.
    Absolute(&'a str),
    /// Start at the publisher's home directory.
    Home(&'a str),
}

impl<'a> CopyPath<'a> {
    /// Parse an absolute path or a name relative to the host account's home.
    ///
    /// # Errors
    /// Reject empty names, parent traversal, another user's home and invalid components.
    pub fn parse(path: &'a str) -> Result<Self, TransferError> {
        if path.starts_with('/') {
            return copy_path(path).map(Self::Absolute);
        }
        let relative = match path.strip_prefix('~') {
            Some(suffix) => suffix.strip_prefix('/').ok_or(TransferError::Path)?,
            None => path.strip_prefix("./").unwrap_or(path),
        };
        check_copy_path(path, relative)?;
        Ok(Self::Home(relative))
    }
}
