#[cfg(target_os = "macos")]
mod darwin;

use crate::transfer::CopyIssue;
use std::fs::File;
use std::io;

/// Access required for an existing copy destination.
#[derive(Clone, Copy)]
pub enum DestinationAccess {
    /// Require the Unix account to own the entry and control writes.
    OwnerOnlyWrite,
    /// Also accept writes by one of the user's groups on owned entries.
    OwnerAndGroup,
    /// Require private Unix directories and owned files inside them.
    Private,
}

impl DestinationAccess {
    pub(super) const fn preserves_directory_modes(self) -> bool {
        matches!(self, Self::OwnerOnlyWrite | Self::OwnerAndGroup)
    }

    /// Check the parent of a named entry. Unix also permits sticky temporary directories
    /// owned by the receiving account or the system. Check the entry separately.
    ///
    /// # Errors
    /// The parent does not meet the destination access policy.
    pub fn check_replace_parent(self, parent: &File) -> io::Result<()> {
        if self.preserves_directory_modes() {
            use rustix::process::geteuid;
            use std::os::unix::fs::MetadataExt as _;

            let metadata = parent.metadata()?;
            if metadata.mode() & 0o1000 != 0
                && (metadata.uid() == 0 || metadata.uid() == geteuid().as_raw())
            {
                #[cfg(target_os = "macos")]
                darwin::check(parent, &metadata, self)?;
                return Ok(());
            }
        }
        self.check(parent)
    }

    /// Check the access rules on an open destination.
    ///
    /// # Errors
    /// Returns an error if the entry fails the access check.
    pub fn check(self, file: &File) -> io::Result<()> {
        use rustix::process::geteuid;
        use std::os::unix::fs::MetadataExt as _;

        let metadata = file.metadata()?;
        let forbidden = match (self, metadata.is_dir()) {
            (Self::OwnerAndGroup, _)
                if metadata.mode() & 0o020 != 0 && belongs_to_group(metadata.gid())? =>
            {
                0o002
            }
            (Self::OwnerOnlyWrite | Self::OwnerAndGroup, _) => 0o022,
            (Self::Private, true) => 0o077,
            (Self::Private, false) => 0,
        };
        if metadata.uid() != geteuid().as_raw() || metadata.mode() & forbidden != 0 {
            let requirement = match self {
                Self::OwnerOnlyWrite
                    if metadata.uid() == geteuid().as_raw()
                        && metadata.mode() & 0o022 == 0o020
                        && belongs_to_group(metadata.gid())? =>
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        CopyIssue::GroupWritable,
                    ));
                }
                Self::OwnerOnlyWrite => {
                    "The destination must belong to this account and allow only this account to write"
                }
                Self::OwnerAndGroup => {
                    "The destination must belong to this account. Only this account and its groups may write"
                }
                Self::Private => "Use a private directory and files owned by this account",
            };
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, requirement));
        }
        #[cfg(target_os = "macos")]
        darwin::check(file, &metadata, self)?;
        Ok(())
    }
}

fn belongs_to_group(group: u32) -> io::Result<bool> {
    use rustix::process::{getegid, getgroups};

    Ok(group == getegid().as_raw() || getgroups()?.iter().any(|id| id.as_raw() == group))
}
