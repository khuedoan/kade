use super::invalid;
use std::collections::HashMap;
use std::fs::{File, Metadata, Permissions};
use std::io::Result;
use std::ops::Range;
use std::os::fd::AsFd as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use tar::Header;

const HEADER_NANOS: Range<usize> = 0..size_of::<u32>();
const NANOS_PER_SECOND: i64 = 1_000_000_000;
const INVALID_TIME: &str = "File modification time is outside the supported range";
const INVALID_MODE: &str = "Invalid copied file permissions";

/// Which source attributes to retain during a transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MetadataPolicy {
    /// Receive only bytes, as for a clipboard image or a drop.
    Discard,
    /// Retain file modification times and Unix owner execute permission.
    PrivateMode,
    /// Retain file modification times and the nine ordinary Unix permission bits.
    PreserveMode,
}

impl MetadataPolicy {
    pub(super) fn capture(self, metadata: &Metadata) -> Result<Option<FileMetadata>> {
        match self {
            Self::Discard => Ok(None),
            Self::PrivateMode | Self::PreserveMode => FileMetadata::read(metadata, self).map(Some),
        }
    }
}

/// Which symbolic link targets the receiver accepts for publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkPolicy {
    /// Require internal targets. A relative target can be dangling or cyclic.
    Internal,
    /// Keep external targets as link data.
    AllowExternal,
}

/// The entries and attributes that a directory transfer accepts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArchivePolicy {
    /// Only directories and regular file contents.
    Plain,
    /// A fresh private copy with internal links and owner-only project files.
    Private,
    /// File metadata and, on Unix, symbolic link data.
    Copy(MetadataPolicy, LinkPolicy),
}

impl ArchivePolicy {
    pub(super) const fn links(self) -> Option<LinkPolicy> {
        match self {
            Self::Plain => None,
            Self::Private => Some(LinkPolicy::Internal),
            Self::Copy(_, links) => Some(links),
        }
    }

    pub(super) const fn accepts_growth(self) -> bool {
        !matches!(self, Self::Plain)
    }

    pub(super) const fn member_metadata(self) -> MetadataPolicy {
        match self {
            Self::Private => MetadataPolicy::PrivateMode,
            Self::Plain | Self::Copy(..) => self.file_metadata(),
        }
    }

    pub(super) const fn preserves_directory_modes(self) -> bool {
        matches!(self, Self::Copy(MetadataPolicy::PreserveMode, _))
    }

    pub(super) fn read_member(self, header: &Header) -> Result<Option<FileMetadata>> {
        let policy = self.member_metadata();
        if policy == MetadataPolicy::Discard
            || (self == Self::Private && header.as_old().mode == [0; 8])
        {
            return Ok(None);
        }
        FileMetadata::read_header(header, policy).map(Some)
    }

    /// The policy for a file transferred outside a folder.
    #[must_use]
    pub const fn file_metadata(self) -> MetadataPolicy {
        match self {
            Self::Plain | Self::Private => MetadataPolicy::Discard,
            Self::Copy(policy, _) => policy,
        }
    }
}

/// The payload of a transfer, before it is published.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Contents {
    /// A regular file with optional source attributes.
    File(Option<FileMetadata>),
    /// A bounded archive with one policy for its entries.
    Directory(ArchivePolicy),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct UnixMode(u16);

impl UnixMode {
    pub(super) fn capture(metadata: &Metadata) -> Self {
        Self(
            u16::try_from(metadata.permissions().mode() & 0o777)
                .expect("ordinary Unix permission bits fit in u16"),
        )
    }

    fn read_header(header: &Header) -> Result<Self> {
        u16::try_from(header.mode()?)
            .ok()
            .filter(|mode| *mode <= 0o777)
            .map(Self)
            .ok_or_else(|| invalid("Invalid copied directory permissions"))
    }

    pub(super) fn write_header(self, header: &mut Header) {
        header.set_mode(u32::from(self.0));
    }

    pub(super) fn bits(self) -> u32 {
        u32::from(self.0)
    }

    pub(super) fn apply(self, file: &File) -> Result<()> {
        file.set_permissions(Permissions::from_mode(self.bits()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FilePermissions {
    Private(bool),
    Source(UnixMode),
}

/// The source attributes that can be applied to a copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileMetadata {
    permissions: FilePermissions,
    /// Signed nanoseconds since the Unix epoch.
    pub modified_ns: i64,
}

impl FileMetadata {
    fn read(metadata: &Metadata, policy: MetadataPolicy) -> Result<Self> {
        let mode = UnixMode::capture(metadata).0;
        let mode = if policy == MetadataPolicy::PreserveMode {
            mode
        } else {
            0o600 | (mode & 0o100)
        };

        let (sign, delta) = match metadata.modified()?.duration_since(UNIX_EPOCH) {
            Ok(duration) => (1, duration),
            Err(error) => (-1, error.duration()),
        };
        let nanos = i128::try_from(delta.as_nanos()).map_err(|_| invalid(INVALID_TIME))?;
        let modified_ns = i64::try_from(sign * nanos).map_err(|_| invalid(INVALID_TIME))?;
        Self::from_wire(policy, mode, modified_ns)
    }

    /// Check the file permission bits against the transfer policy.
    ///
    /// # Errors
    /// Rejects modes outside the policy or metadata on a private drop.
    pub fn from_wire(policy: MetadataPolicy, mode: u16, modified_ns: i64) -> Result<Self> {
        let permissions = match (policy, mode) {
            (MetadataPolicy::PrivateMode, 0o600) => FilePermissions::Private(false),
            (MetadataPolicy::PrivateMode, 0o700) => FilePermissions::Private(true),
            (MetadataPolicy::PreserveMode, 0..=0o777) => FilePermissions::Source(UnixMode(mode)),
            _ => return Err(invalid(INVALID_MODE)),
        };
        Ok(Self {
            permissions,
            modified_ns,
        })
    }

    /// The permission bits to send.
    #[must_use]
    pub const fn mode(self) -> u16 {
        match self.permissions {
            FilePermissions::Private(false) => 0o600,
            FilePermissions::Private(true) => 0o700,
            FilePermissions::Source(mode) => mode.0,
        }
    }

    pub(super) const fn preserves_mode(self) -> bool {
        matches!(self.permissions, FilePermissions::Source(_))
    }

    const fn source_mode(self) -> Option<UnixMode> {
        match self.permissions {
            FilePermissions::Source(mode) => Some(mode),
            FilePermissions::Private(_) => None,
        }
    }

    pub(super) fn write_header(self, header: &mut Header) {
        header.set_mode(u32::from(self.mode()));
        let seconds = self.modified_ns.div_euclid(NANOS_PER_SECOND);
        let nanos = u32::try_from(self.modified_ns.rem_euclid(NANOS_PER_SECOND))
            .expect("nanoseconds within one second");
        header.set_mtime(seconds.cast_unsigned());
        let ustar = header.as_ustar_mut().expect("Kade creates USTAR headers");
        ustar.pad[HEADER_NANOS].copy_from_slice(&nanos.to_be_bytes());
    }

    pub(super) fn read_header(header: &Header, policy: MetadataPolicy) -> Result<Self> {
        let mode = u16::try_from(header.mode()?).map_err(|_| invalid(INVALID_MODE))?;
        let ustar = header
            .as_ustar()
            .ok_or_else(|| invalid("Expected a USTAR file"))?;
        let bytes = ustar.pad[HEADER_NANOS]
            .try_into()
            .expect("u32 nanosecond field");
        let nanos = i64::from(u32::from_be_bytes(bytes));
        if nanos >= NANOS_PER_SECOND {
            return Err(invalid(INVALID_TIME));
        }
        let seconds = i128::from(header.mtime()?.cast_signed());
        let modified_ns = i64::try_from(seconds * i128::from(NANOS_PER_SECOND) + i128::from(nanos))
            .map_err(|_| invalid(INVALID_TIME))?;
        Self::from_wire(policy, mode, modified_ns)
    }

    fn apply_time(self, file: &File) -> Result<()> {
        let delta = Duration::from_nanos(self.modified_ns.unsigned_abs());
        let modified = if self.modified_ns < 0 {
            UNIX_EPOCH.checked_sub(delta)
        } else {
            UNIX_EPOCH.checked_add(delta)
        }
        .ok_or_else(|| invalid(INVALID_TIME))?;
        file.set_modified(modified)
    }
}

pub(super) fn finish(file: &File, metadata: Option<FileMetadata>) -> Result<()> {
    if let Some(metadata) = metadata {
        metadata.apply_time(file)?;
        UnixMode(metadata.mode()).apply(file)?;
    }
    file.sync_all()
}

#[derive(Default)]
pub(super) struct DirectoryModes(HashMap<PathBuf, UnixMode>);

impl DirectoryModes {
    pub(super) fn at(&self, path: &Path) -> Option<UnixMode> {
        self.0.get(path).copied()
    }

    pub(super) fn read_root(&mut self, header: &Header) -> Result<()> {
        if header.as_ustar().is_none() || self.at(Path::new("")).is_some() {
            return Err(invalid("Invalid folder root entry"));
        }
        self.0
            .insert(PathBuf::new(), UnixMode::read_header(header)?);
        Ok(())
    }

    pub(super) fn read_member(&mut self, path: &Path, header: &Header) -> Result<()> {
        if self.at(Path::new("")).is_some() {
            self.0
                .insert(path.to_owned(), UnixMode::read_header(header)?);
        }
        Ok(())
    }
}

pub(super) struct DeferredModes {
    files: Option<HashMap<PathBuf, UnixMode>>,
    pub(super) directories: DirectoryModes,
}

impl DeferredModes {
    pub(super) fn new(policy: MetadataPolicy) -> Self {
        Self::with_preservation(policy == MetadataPolicy::PreserveMode)
    }

    pub(super) fn with_preservation(preserves_mode: bool) -> Self {
        Self {
            files: preserves_mode.then(HashMap::new),
            directories: DirectoryModes::default(),
        }
    }

    pub(super) const fn preserves_mode(&self) -> bool {
        self.files.is_some()
    }

    pub(super) fn at(&self, path: &Path) -> Option<u32> {
        self.files.as_ref()?.get(path).map(|mode| u32::from(mode.0))
    }

    pub(super) fn finish_member(
        &mut self,
        path: PathBuf,
        file: &File,
        metadata: Option<FileMetadata>,
    ) -> Result<()> {
        if let Some(modes) = &mut self.files
            && let Some(metadata) = metadata
            && let Some(mode) = metadata.source_mode()
        {
            metadata.apply_time(file)?;
            file.sync_all()?;
            modes.insert(path, mode);
            return Ok(());
        }

        finish(file, metadata)
    }

    pub(super) fn apply(
        &self,
        directory: &super::merge::Directory,
        root: &Path,
        canceled: &impl Fn() -> bool,
    ) -> Result<()> {
        let Some(modes) = &self.files else {
            return Ok(());
        };
        super::check_active(canceled)?;
        for (path, mode) in modes {
            super::check_active(canceled)?;
            let path = root.join(path);
            let (parent, name) = super::member_parent(directory, &path)?;
            let file = super::open_entry(parent.as_fd(), Path::new(name))?;
            if !file.metadata()?.is_file() {
                return Err(invalid("Expected a regular file"));
            }
            mode.apply(&file)?;
            file.sync_all()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
