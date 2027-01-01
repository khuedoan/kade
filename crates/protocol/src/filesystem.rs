//! Names, sizes and wire fields for file requests and previews.

use std::fmt;
use thiserror::Error;

mod publication;
pub use publication::{MAX_PUBLICATION_REPLY, UPLOAD_FAILURE_REPLY, UploadFailure};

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

/// Maximum active paths on one file watch stream.
pub const MAX_WATCH_PATHS: usize = 1024;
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

/// How to publish one staged copy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WriteMode {
    /// Create a new entry without replacing an existing one.
    #[default]
    New,
    /// Confirm matching files and add missing entries to directories.
    Reconcile,
    /// Allow a regular file to replace an existing regular file.
    ReplaceFile,
    /// Merge directories and update file contents and safe metadata.
    Refresh,
}

/// Which Unix permissions a copy retains.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CopyPermissions {
    /// Use a private mode, with the source owner execute bit.
    #[default]
    Private,
    /// Retain the nine ordinary Unix permission bits.
    PreserveMode,
}

/// Whether the caller consents to installing links that can leave a copied tree.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CopyLinks {
    /// Keep links within the copied tree.
    #[default]
    Internal,
    /// Allow external target text.
    AllowExternal,
}

/// Attributes to retain in an ordinary copy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CopyAttributes {
    /// The Unix permission bits to retain.
    pub permissions: CopyPermissions,
    /// The target text to accept for symbolic links.
    pub links: CopyLinks,
}

const UPLOAD_MODE_FLAG: u8 = 4;
const UPLOAD_LINK_FLAG: u8 = 8;
const KEYED_REPLACE: u8 = 0x12;
const KEYED_NEW: u8 = 0x13;

/// Destination kind for an upload stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UploadKind {
    /// Save each item under a fresh private directory.
    Private,
    /// Resolve one granted destination for the whole batch.
    Named(CopyAttributes),
    /// Keep stable private paths for this device across retries.
    Keyed {
        /// Policy for an existing entry owned by this device.
        mode: WriteMode,
        /// Metadata and symbolic link policy for this copy.
        attributes: CopyAttributes,
    },
}

/// Fixed fields before the destination and each item.
pub struct UploadBatchHeader {
    /// The number of items that must arrive before publication.
    pub items: usize,
    /// The destination fields that follow.
    pub kind: UploadKind,
}

impl UploadBatchHeader {
    /// Encode the bounded item count and destination kind.
    ///
    /// # Errors
    /// Rejects an empty or oversized batch.
    pub fn encode(self) -> Result<[u8; 3], TransferError> {
        if !(1..=MAX_BATCH_ITEMS).contains(&self.items) {
            return Err(TransferError::Batch);
        }
        let [high, low] = u16::try_from(self.items)
            .map_err(|_| TransferError::Batch)?
            .to_be_bytes();
        let (kind, attributes) = match self.kind {
            UploadKind::Private => return Ok([high, low, 0]),
            UploadKind::Named(attributes) => (1, attributes),
            UploadKind::Keyed { mode, attributes } => {
                let tag = match mode {
                    WriteMode::Reconcile => 2,
                    WriteMode::Refresh => 3,
                    WriteMode::ReplaceFile => KEYED_REPLACE,
                    WriteMode::New => KEYED_NEW,
                };
                (tag, attributes)
            }
        };
        let mode = if attributes.permissions == CopyPermissions::PreserveMode {
            UPLOAD_MODE_FLAG
        } else {
            0
        };
        let links = if attributes.links == CopyLinks::AllowExternal {
            UPLOAD_LINK_FLAG
        } else {
            0
        };
        let kind = kind | mode | links;
        Ok([high, low, kind])
    }

    /// Read the batch header before allocating staging resources.
    ///
    /// # Errors
    /// Rejects an unknown destination kind or invalid item count.
    pub fn decode([high, low, kind]: [u8; 3]) -> Result<Self, TransferError> {
        let items = usize::from(u16::from_be_bytes([high, low]));
        if !(1..=MAX_BATCH_ITEMS).contains(&items) {
            return Err(TransferError::Batch);
        }
        let attributes = CopyAttributes {
            permissions: if kind & UPLOAD_MODE_FLAG == 0 {
                CopyPermissions::Private
            } else {
                CopyPermissions::PreserveMode
            },
            links: if kind & UPLOAD_LINK_FLAG == 0 {
                CopyLinks::Internal
            } else {
                CopyLinks::AllowExternal
            },
        };
        let keyed = |mode| UploadKind::Keyed { mode, attributes };
        let kind = match kind & !(UPLOAD_MODE_FLAG | UPLOAD_LINK_FLAG) {
            0 if kind == 0 => UploadKind::Private,
            1 => UploadKind::Named(attributes),
            2 => keyed(WriteMode::Reconcile),
            3 => keyed(WriteMode::Refresh),
            KEYED_REPLACE => keyed(WriteMode::ReplaceFile),
            KEYED_NEW => keyed(WriteMode::New),
            _ => return Err(TransferError::Batch),
        };
        Ok(Self { items, kind })
    }
}

/// How to resolve the destination of a copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyLayout {
    /// Keep the source name when the destination is a directory.
    Automatic,
    /// Require an existing directory and keep each source name.
    Directory,
    /// Use the exact path, including when it already names a directory.
    Exact,
}

/// The requested name and policy for a granted upload.
pub struct NamedUpload<'a> {
    /// Absolute destination or path relative to the publisher's home.
    pub path: &'a str,
    /// How to resolve the name inside the write grant.
    pub layout: CopyLayout,
    /// Whether a regular file can be replaced.
    pub mode: WriteMode,
}

/// Fixed fields before the destination path and ordinary upload prefix.
pub struct NamedUploadHeader {
    /// Number of UTF-8 path bytes.
    pub path_len: usize,
    /// How to resolve the name inside the write grant.
    pub layout: CopyLayout,
    /// Whether a regular file can be replaced.
    pub mode: WriteMode,
}

impl NamedUpload<'_> {
    /// Encode the destination before opening the publisher stream.
    ///
    /// # Errors
    /// Rejects invalid destination paths.
    pub fn prefix(self) -> Result<Vec<u8>, TransferError> {
        CopyPath::parse(self.path)?;
        let path = self.path.as_bytes();
        let length = u16::try_from(path.len()).map_err(|_| TransferError::Path)?;
        let mode = match self.mode {
            WriteMode::New => 0,
            WriteMode::ReplaceFile => 2,
            WriteMode::Reconcile => 4,
            WriteMode::Refresh => 6,
        };
        let layout = match self.layout {
            CopyLayout::Automatic => 0,
            CopyLayout::Directory => 1,
            CopyLayout::Exact => 8,
        };
        let flags = layout | mode;
        let mut prefix = Vec::with_capacity(3 + path.len());
        prefix.extend(length.to_be_bytes());
        prefix.push(flags);
        prefix.extend(path);
        Ok(prefix)
    }
}

impl NamedUploadHeader {
    /// Validate a named upload header before reading the path.
    ///
    /// # Errors
    /// Rejects invalid lengths or flags.
    pub fn decode([hi, lo, flags]: [u8; 3]) -> Result<Self, TransferError> {
        let path_len = usize::from(u16::from_be_bytes([hi, lo]));
        if !(1..=MAX_HOST_PATH).contains(&path_len) {
            return Err(TransferError::Path);
        }
        Ok(Self {
            path_len,
            layout: match flags & !6 {
                0 => CopyLayout::Automatic,
                1 => CopyLayout::Directory,
                8 => CopyLayout::Exact,
                _ => return Err(TransferError::Path),
            },
            mode: match flags & 6 {
                2 => WriteMode::ReplaceFile,
                4 => WriteMode::Reconcile,
                6 => WriteMode::Refresh,
                _ => WriteMode::New,
            },
        })
    }
}

/// High bit of the path length for a directory upload or a recursive download request.
const FOLDER_FLAG: u16 = 1 << 15;
const CHECKED_FLAG: u16 = 1 << 14;
const COPY_FLAG: u16 = 1 << 13;
const COPY_EXTERNAL_LINKS_FLAG: u16 = 1 << 12;
const COPY_LENGTH_MASK: u16 = COPY_EXTERNAL_LINKS_FLAG - 1;
const _: () = assert!(
    MAX_HOST_PATH == COPY_LENGTH_MASK as usize + 1,
    "The largest zero-based copy path length must fill the length field"
);

/// A successful download carries a bounded directory archive in place of a regular file.
pub const DIRECTORY_REPLY: u8 = 2;

/// How the publisher opens the path and formats the reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadMode {
    /// Read a preview or select paths.
    Read,
    /// Check every path component for a fresh private transfer.
    Checked,
    /// Check every path component and apply the requested copy attributes.
    Copy(CopyAttributes),
}

/// Fixed record after a copied file's upload name or download size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileHeader {
    mode: u16,
    /// Signed nanoseconds since the Unix epoch.
    pub modified_ns: i64,
}

impl FileHeader {
    /// Two permission bytes and one signed timestamp.
    pub const LEN: usize = 10;

    /// Check the ordinary Unix permission bits before constructing a wire record.
    ///
    /// # Errors
    /// Rejects permissions outside the nine ordinary bits.
    pub const fn try_new(mode: u16, modified_ns: i64) -> Result<Self, TransferError> {
        if mode > 0o777 {
            return Err(TransferError::Metadata);
        }
        Ok(Self { mode, modified_ns })
    }

    /// Ordinary Unix permission bits.
    #[must_use]
    pub const fn mode(self) -> u16 {
        self.mode
    }

    /// Encode the permission bits and modification time.
    #[must_use]
    pub fn encode(self) -> [u8; Self::LEN] {
        let mut bytes = [0; Self::LEN];
        bytes[..2].copy_from_slice(&self.mode.to_be_bytes());
        bytes[2..].copy_from_slice(&self.modified_ns.to_be_bytes());
        bytes
    }

    /// Decode the metadata of a regular file.
    ///
    /// # Errors
    /// Rejects permissions outside the nine ordinary bits.
    pub const fn decode([high, low, time @ ..]: [u8; Self::LEN]) -> Result<Self, TransferError> {
        Self::try_new(u16::from_be_bytes([high, low]), i64::from_be_bytes(time))
    }
}

/// How brackets in a remote source component are interpreted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionSyntax {
    /// Expand brackets as wildcard character classes.
    Wildcard,
    /// Prefer an existing bracketed name over its character class matches.
    PreferBracketNames,
}

impl SelectionSyntax {
    /// Whether an exact name can take precedence in this component.
    #[must_use]
    pub fn prefers_name(self, component: &str) -> bool {
        self == Self::PreferBracketNames
            && component.contains('[')
            && !component.contains(['*', '?'])
    }
}

/// Paths selected by the publisher before a copy.
pub enum SelectedPaths {
    /// One path selected without wildcard expansion.
    Exact(String),
    /// Paths selected by wildcard expansion.
    Pattern(Vec<String>),
}

/// How a publisher handles parents while selecting source names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionMode {
    /// Expand a pattern without traversing symbolic links.
    Wildcard,
    /// Resolve the parent of an explicitly named file or directory.
    ResolveParent,
    /// Resolve only the fixed prefix before expanding a pattern.
    ResolvePrefix,
}

impl SelectionMode {
    const PARENT: u16 = 1 << 15;
    const PREFIX: u16 = 1 << 14;

    /// Encode the selection rule with the number of available batch slots.
    ///
    /// # Errors
    /// Rejects an empty or oversized batch.
    pub fn encode(self, limit: usize) -> Result<[u8; 2], TransferError> {
        if !(1..=MAX_BATCH_ITEMS).contains(&limit) {
            return Err(TransferError::Batch);
        }
        let flag = match self {
            Self::Wildcard => 0,
            Self::ResolveParent => Self::PARENT,
            Self::ResolvePrefix => Self::PREFIX,
        };
        Ok((flag | u16::try_from(limit).map_err(|_| TransferError::Batch)?).to_be_bytes())
    }

    /// Read a selection rule and a bounded match count.
    ///
    /// # Errors
    /// Rejects conflicting rules, zero and counts above the batch limit.
    pub fn decode(bytes: [u8; 2]) -> Result<(Self, usize), TransferError> {
        let value = u16::from_be_bytes(bytes);
        let flags = Self::PARENT | Self::PREFIX;
        let mode = match value & flags {
            0 => Self::Wildcard,
            Self::PARENT => Self::ResolveParent,
            Self::PREFIX => Self::ResolvePrefix,
            _ => return Err(TransferError::Batch),
        };
        let limit = usize::from(value & !flags);
        if !(1..=MAX_BATCH_ITEMS).contains(&limit) {
            return Err(TransferError::Batch);
        }
        Ok((mode, limit))
    }
}

/// Path size and request mode for a download.
pub struct DownloadHeader {
    /// Number of UTF-8 path bytes that follow this header.
    pub path_len: usize,
    /// The caller permits a directory tree as well as a regular file.
    pub recursive: bool,
    /// The path checks and metadata that the caller requests.
    pub mode: DownloadMode,
}

impl DownloadHeader {
    /// Encode the request length, directory permission and copy attributes.
    ///
    /// # Errors
    /// Rejects missing or oversized paths.
    pub fn encode(self) -> Result<[u8; 2], TransferError> {
        if !(1..=MAX_HOST_PATH).contains(&self.path_len) {
            return Err(TransferError::Path);
        }
        let length = u16::try_from(self.path_len).map_err(|_| TransferError::Path)?;
        let folder = if self.recursive { FOLDER_FLAG } else { 0 };
        let path = match self.mode {
            DownloadMode::Read => length,
            DownloadMode::Checked => CHECKED_FLAG | length,
            DownloadMode::Copy(attributes) => {
                let permissions = if attributes.permissions == CopyPermissions::Private {
                    CHECKED_FLAG
                } else {
                    0
                };
                let links = if attributes.links == CopyLinks::AllowExternal {
                    COPY_EXTERNAL_LINKS_FLAG
                } else {
                    0
                };
                let zero_based_len = length - 1;
                COPY_FLAG | permissions | links | zero_based_len
            }
        };
        Ok((folder | path).to_be_bytes())
    }

    /// Validate the request before allocating the path buffer.
    ///
    /// # Errors
    /// Rejects missing or oversized paths.
    pub fn decode(bytes: [u8; 2]) -> Result<Self, TransferError> {
        let tag = u16::from_be_bytes(bytes);
        let path = tag & !(FOLDER_FLAG | CHECKED_FLAG | COPY_FLAG);
        let (mode, path_len) = if tag & COPY_FLAG != 0 {
            let permissions = if tag & CHECKED_FLAG != 0 {
                CopyPermissions::Private
            } else {
                CopyPermissions::PreserveMode
            };
            let links = if tag & COPY_EXTERNAL_LINKS_FLAG == 0 {
                CopyLinks::Internal
            } else {
                CopyLinks::AllowExternal
            };
            (
                DownloadMode::Copy(CopyAttributes { permissions, links }),
                usize::from(path & COPY_LENGTH_MASK) + 1,
            )
        } else {
            let mode = if tag & CHECKED_FLAG == 0 {
                DownloadMode::Read
            } else {
                DownloadMode::Checked
            };
            (mode, usize::from(path))
        };
        if !(1..=MAX_HOST_PATH).contains(&path_len) {
            return Err(TransferError::Path);
        }
        Ok(Self {
            path_len,
            recursive: tag & FOLDER_FLAG != 0,
            mode,
        })
    }
}

/// The name and attributes of one staged upload.
pub enum UploadName<'a> {
    /// A regular file. Only fresh private uploads omit metadata.
    File(CopyName<'a>, Option<FileHeader>),
    /// A bounded archive of regular files and directories.
    Folder(CopyName<'a>),
}

impl UploadName<'_> {
    /// Encode the fixed header and name before opening a stream.
    ///
    /// # Errors
    /// Rejects an oversized transfer or an invalid archive length.
    pub fn prefix(self, size: u64) -> Result<Vec<u8>, TransferError> {
        let (name, flag, metadata, limit) = match self {
            Self::File(name, metadata) => (name, 0, metadata, TransferLimit::File),
            Self::Folder(name) => (name, FOLDER_FLAG, None, TransferLimit::Tree),
        };
        let name = name.as_str();
        let length = u16::try_from(name.len()).map_err(|_| TransferError::Name)?;
        limit.validate(size)?;
        let mut bytes = Vec::with_capacity(10 + name.len() + FileHeader::LEN);
        bytes.extend((length | flag).to_be_bytes());
        bytes.extend(size.to_be_bytes());
        bytes.extend(name.as_bytes());
        if let Some(metadata) = metadata {
            bytes.extend(metadata.encode());
        }
        Ok(bytes)
    }
}

/// Limits checked before the receiver allocates memory or opens a file.
pub struct UploadHeader {
    /// Number of name bytes that follow this header.
    pub name_len: usize,
    /// Number of content bytes after the name and any file metadata.
    pub size: u64,
    /// Whether the contents are a folder archive.
    pub is_folder: bool,
}

impl UploadHeader {
    /// Read the size, name length and archive bit.
    ///
    /// # Errors
    /// Rejects an invalid name length or oversized transfer.
    pub fn decode(
        [hi, lo, b0, b1, b2, b3, b4, b5, b6, b7]: [u8; 10],
    ) -> Result<Self, TransferError> {
        let tag = u16::from_be_bytes([hi, lo]);
        let name_len = usize::from(tag & !FOLDER_FLAG);
        if !(1..=MAX_FILE_NAME).contains(&name_len) {
            return Err(TransferError::Name);
        }
        let size = u64::from_be_bytes([b0, b1, b2, b3, b4, b5, b6, b7]);
        let is_folder = tag & FOLDER_FLAG != 0;
        let limit = if is_folder {
            TransferLimit::Tree
        } else {
            TransferLimit::File
        };
        limit.validate(size)?;
        Ok(Self {
            name_len,
            size,
            is_folder,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_preserves_the_count_and_the_source_policy() {
        for mode in [
            SelectionMode::Wildcard,
            SelectionMode::ResolveParent,
            SelectionMode::ResolvePrefix,
        ] {
            for count in [1, MAX_BATCH_ITEMS] {
                let bytes = mode.encode(count).unwrap();
                assert_eq!(SelectionMode::decode(bytes).unwrap(), (mode, count));
            }
            for count in [0, MAX_BATCH_ITEMS + 1] {
                mode.encode(count).unwrap_err();
            }
        }
        for invalid in [0_u16, 0x4000, 0x8000, 0xc001, 0xffff] {
            SelectionMode::decode(invalid.to_be_bytes()).unwrap_err();
        }
    }

    #[test]
    fn download_request_preserves_copy_attributes_and_checks_path_lengths() -> anyhow::Result<()> {
        let mut modes = vec![DownloadMode::Read, DownloadMode::Checked];
        for permissions in [CopyPermissions::Private, CopyPermissions::PreserveMode] {
            for links in [CopyLinks::Internal, CopyLinks::AllowExternal] {
                modes.push(DownloadMode::Copy(CopyAttributes { permissions, links }));
            }
        }
        for recursive in [false, true] {
            for &mode in &modes {
                for size in [1, MAX_HOST_PATH] {
                    let header = DownloadHeader {
                        path_len: size,
                        recursive,
                        mode,
                    };
                    let request = DownloadHeader::decode(header.encode()?)?;
                    assert_eq!(request.path_len, size);
                    assert_eq!(request.recursive, recursive);
                    assert_eq!(request.mode, mode);
                }
                for size in [0, MAX_HOST_PATH + 1] {
                    assert_eq!(
                        DownloadHeader {
                            path_len: size,
                            recursive,
                            mode,
                        }
                        .encode(),
                        Err(TransferError::Path)
                    );
                }
            }
            let flag = if recursive { FOLDER_FLAG } else { 0 };
            for size in [0, MAX_HOST_PATH + 1] {
                let raw = (flag | u16::try_from(size)?).to_be_bytes();
                assert!(matches!(
                    DownloadHeader::decode(raw),
                    Err(TransferError::Path)
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn upload_policy_is_bound_to_the_destination_kind() -> anyhow::Result<()> {
        let mut kinds = vec![UploadKind::Private];
        for permissions in [CopyPermissions::Private, CopyPermissions::PreserveMode] {
            for links in [CopyLinks::Internal, CopyLinks::AllowExternal] {
                let attributes = CopyAttributes { permissions, links };
                kinds.push(UploadKind::Named(attributes));
                for mode in [
                    WriteMode::New,
                    WriteMode::Reconcile,
                    WriteMode::Refresh,
                    WriteMode::ReplaceFile,
                ] {
                    kinds.push(UploadKind::Keyed { mode, attributes });
                }
            }
        }
        for kind in kinds {
            let header = UploadBatchHeader { items: 2, kind };
            let received = UploadBatchHeader::decode(header.encode()?)?;
            assert_eq!(received.items, 2);
            assert_eq!(received.kind, kind);
        }
        for kind in [UPLOAD_MODE_FLAG, UPLOAD_LINK_FLAG, 16] {
            assert!(UploadBatchHeader::decode([0, 1, kind]).is_err());
        }
        Ok(())
    }

    #[test]
    fn upload_prefix_preserves_utf8_lengths_and_the_archive_bit() -> anyhow::Result<()> {
        let name = "界".repeat(85);
        let component = CopyName::parse(&name)?;
        for (entry, folder) in [
            (UploadName::File(component, None), false),
            (UploadName::Folder(component), true),
        ] {
            let size = if folder {
                TransferLimit::Tree
            } else {
                TransferLimit::File
            }
            .bytes();
            let prefix = entry.prefix(size)?;
            let header = UploadHeader::decode(prefix[..10].try_into()?)?;
            assert_eq!(header.is_folder, folder);
            assert_eq!(header.name_len, MAX_FILE_NAME);
            assert_eq!(header.size, size);
            assert_eq!(&prefix[10..], name.as_bytes());
        }
        for invalid in ["", ".", "..", "../escape", "a/b", "a\0b", &"x".repeat(256)] {
            assert_eq!(CopyName::parse(invalid), Err(TransferError::Name));
        }
        assert_eq!(
            UploadName::Folder(CopyName::parse("work")?).prefix(TransferLimit::Tree.bytes() + 1),
            Err(TransferError::Size(TransferLimit::Tree))
        );
        assert!(UploadHeader::decode([0; 10]).is_err());
        let mut name_too_long = [0; 10];
        name_too_long[..2].copy_from_slice(&256_u16.to_be_bytes());
        assert!(matches!(
            UploadHeader::decode(name_too_long),
            Err(TransferError::Name)
        ));
        let mut large = [0xff; 10];
        large[..2].copy_from_slice(&1_u16.to_be_bytes());
        assert!(UploadHeader::decode(large).is_err());
        Ok(())
    }

    #[test]
    fn one_stream_can_use_the_full_batch_budget() -> anyhow::Result<()> {
        for item in [TransferLimit::File, TransferLimit::Tree] {
            let size = 16_u64 * 1024 * 1024 * 1024;
            item.validate(size)?;
            assert_eq!(item.validate(size + 1), Err(TransferError::Size(item)));
            let mut batch = CopyBudget::default();
            assert_eq!(batch.reserved_bytes(), 0);
            batch.reserve(size)?;
            assert_eq!(batch.reserve(1), Err(TransferError::BatchBytes));
            assert_eq!(batch.reserved_bytes(), size);
        }
        Ok(())
    }

    #[test]
    fn transfer_sizes_are_checked_before_the_payload() -> anyhow::Result<()> {
        assert_eq!(
            TransferLimit::Clipboard.validate(TransferLimit::Clipboard.bytes() + 1),
            Err(TransferError::Size(TransferLimit::Clipboard))
        );
        for size in [0, 512, 1025, 1535] {
            assert_eq!(
                UploadName::Folder(CopyName::parse("tree")?).prefix(size),
                Err(TransferError::ArchiveLength)
            );
            let mut raw = [0; 10];
            raw[..2].copy_from_slice(&(FOLDER_FLAG | 4).to_be_bytes());
            raw[2..].copy_from_slice(&size.to_be_bytes());
            assert!(matches!(
                UploadHeader::decode(raw),
                Err(TransferError::ArchiveLength)
            ));
        }

        let mut budget = CopyBudget::default();
        assert_eq!(budget.reserve(u64::MAX), Err(TransferError::BatchBytes));
        for _ in 0..4 {
            budget.reserve(4 * 1024 * 1024 * 1024)?;
        }
        assert_eq!(budget.reserve(1), Err(TransferError::BatchBytes));
        budget.reserve(0)?;
        Ok(())
    }

    #[test]
    fn file_header_keeps_signed_nanoseconds_and_rejects_other_flags() -> anyhow::Result<()> {
        for modified_ns in [i64::MIN, -1, 0, 1_700_000_000_123_456_789, i64::MAX] {
            for mode in [0, 0o600, 0o700, 0o750, 0o777] {
                let header = FileHeader::try_new(mode, modified_ns)?;
                let prefix = UploadName::File(CopyName::parse("界")?, Some(header)).prefix(5)?;
                assert_eq!(&prefix[..2], &3_u16.to_be_bytes());
                assert_eq!(&prefix[2..10], &5_u64.to_be_bytes());
                assert_eq!(&prefix[10..13], "界".as_bytes());
                assert_eq!(&prefix[13..15], &mode.to_be_bytes());
                assert_eq!(&prefix[15..], &modified_ns.to_be_bytes());
                assert_eq!(FileHeader::decode(prefix[13..].try_into()?)?, header);
            }
        }
        for mode in [0o1000_u16, 0o4750, 0o40750, u16::MAX] {
            let mut bytes = [0; FileHeader::LEN];
            bytes[..2].copy_from_slice(&mode.to_be_bytes());
            assert_eq!(FileHeader::decode(bytes), Err(TransferError::Metadata));
        }
        Ok(())
    }

    #[test]
    fn only_copy_requests_accept_names_relative_to_the_host_home() {
        let name = "projects/界";
        for path in [name, "./projects/界", "~/projects/界"] {
            assert_eq!(CopyPath::parse(path), Ok(CopyPath::Home(name)));
            assert_eq!(copy_path(path), Err(TransferError::Path));
            assert_eq!(host_path(path), Err(TransferError::Path));
        }
        assert_eq!(CopyPath::parse("/name"), Ok(CopyPath::Absolute("/name")));
        for path in [
            "",
            ".",
            "~",
            "~/",
            "~user/a",
            "~//a",
            "../a",
            "./../a",
            "/./a",
            "bad\0name",
            "one//two",
            "one/./two",
            "project/",
            &"n".repeat(MAX_HOST_PATH + 1),
        ] {
            assert_eq!(CopyPath::parse(path), Err(TransferError::Path), "{path:?}");
        }
    }

    #[test]
    fn copy_paths_keep_unix_names_and_preview_keeps_its_own_rules() -> anyhow::Result<()> {
        let name = "Icon\r\n\t\\file\x1b";
        let relative = format!("parent\\dir/{name}");
        let absolute = format!("/{relative}");
        assert_eq!(CopyName::from_source_path(&absolute)?.as_str(), name);
        assert_eq!(copy_path(&absolute)?, absolute);
        assert_eq!(CopyPath::parse(&relative)?, CopyPath::Home(&relative));
        assert_eq!(host_path(&absolute), Err(TransferError::Path));
        Ok(())
    }

    #[test]
    fn named_upload_keeps_the_path_separate_from_the_write_policy() -> anyhow::Result<()> {
        let prefix = NamedUpload {
            path: "/incoming/界",
            layout: CopyLayout::Directory,
            mode: WriteMode::ReplaceFile,
        }
        .prefix()?;
        let header = NamedUploadHeader::decode(prefix[..3].try_into()?)?;
        assert_eq!(header.path_len, "/incoming/界".len());
        assert_eq!(header.layout, CopyLayout::Directory);
        assert_eq!(header.mode, WriteMode::ReplaceFile);
        assert_eq!(&prefix[3..], b"/incoming/\xe7\x95\x8c");
        for path in [
            "relative",
            "/folder//file",
            "/folder/../file",
            "/folder/./file",
        ] {
            assert_eq!(copy_path(path), Err(TransferError::Path));
        }
        assert!(NamedUploadHeader::decode([0, 0, 0]).is_err());
        assert_eq!(
            NamedUploadHeader::decode([0, 1, 4])?.mode,
            WriteMode::Reconcile
        );
        assert!(NamedUploadHeader::decode([0, 1, 9]).is_err());
        for layout in [
            CopyLayout::Automatic,
            CopyLayout::Directory,
            CopyLayout::Exact,
        ] {
            for mode in [
                WriteMode::New,
                WriteMode::ReplaceFile,
                WriteMode::Reconcile,
                WriteMode::Refresh,
            ] {
                let prefix = NamedUpload {
                    path: "/output",
                    layout,
                    mode,
                }
                .prefix()?;
                let parsed = NamedUploadHeader::decode(prefix[..3].try_into()?)?;
                assert_eq!((parsed.layout, parsed.mode), (layout, mode));
            }
        }
        Ok(())
    }
}
