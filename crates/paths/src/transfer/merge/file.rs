use super::{Comparison, DestinationAccess, Directory, Identity, TreeEntry, conflict, unix};
use crate::transfer::{CopyIssue, check_active};
use rustix::fs::fchown;
use rustix::process::Gid;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{File, Metadata, Permissions};
use std::io::{self, ErrorKind, Read as _, Seek as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::SystemTime;

impl Comparison<'_> {
    pub(super) fn file_replacement(
        &self,
        incoming: &File,
        saved: &File,
        path: &Path,
    ) -> io::Result<Option<FileState>> {
        self.access.check(saved)?;
        let state = FileState::read(saved)?;
        let admission = state.admission(self.access);
        if admission == FileAdmission::Reject {
            return Err(unix::unsupported_entry());
        }

        let metadata = incoming.metadata()?;
        let mode = state.replacement_mode(
            file_mode(&metadata),
            self.modes.preserves_mode(),
            self.access,
        );
        let published_mode = self.modes.at(path).unwrap_or(mode);
        let same_attributes =
            metadata.modified()? == state.modified && published_mode == state.mode;
        let keep_matching = admission == FileAdmission::KeepMatching;

        if (!self.refresh || same_attributes || keep_matching)
            && metadata.len() == state.size
            && same_bytes(incoming, saved, state.size, self.canceled)?
        {
            if FileState::read(saved)? != state {
                return Err(conflict());
            }
            return Ok(None);
        }

        if keep_matching {
            return Err(conflict());
        }
        if !self.refresh {
            let difference = if path.as_os_str().is_empty() {
                CopyIssue::DifferentFile
            } else {
                CopyIssue::DifferentMember
            };
            return Err(io::Error::new(ErrorKind::AlreadyExists, difference));
        }

        state.prepare_replacement(incoming, mode)?;
        Ok(Some(state))
    }
}

fn same_bytes(
    mut incoming: &File,
    mut saved: &File,
    mut remaining: u64,
    canceled: &dyn Fn() -> bool,
) -> io::Result<bool> {
    incoming.rewind()?;
    saved.rewind()?;
    let mut left = vec![0; 64 * 1024];
    let mut right = vec![0; left.len()];

    while remaining > 0 {
        check_active(canceled)?;
        let count = usize::try_from(remaining)
            .unwrap_or(usize::MAX)
            .min(left.len());
        incoming.read_exact(&mut left[..count])?;
        saved.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
        remaining -= count as u64;
    }

    Ok(incoming.read(&mut [0])? == 0 && saved.read(&mut [0])? == 0)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct FileState {
    identity: Identity,
    modified: SystemTime,
    changed: (i64, i64),
    group: Gid,
    links: u64,
    mode: u32,
    size: u64,
}

impl FileState {
    fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            identity: Identity::of(&metadata),
            modified: metadata.modified()?,
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            group: Gid::from_raw(metadata.gid()),
            links: metadata.nlink(),
            mode: file_mode(&metadata),
            size: metadata.len(),
        })
    }

    pub(super) fn check(
        &self,
        parent: &Directory,
        name: &OsStr,
        access: DestinationAccess,
    ) -> io::Result<File> {
        let TreeEntry::File(file) = unix::entry(parent, name)? else {
            return Err(conflict());
        };
        access.check(&file)?;
        if Self::read(&file)? != *self {
            return Err(conflict());
        }
        Ok(file)
    }

    pub(super) fn replaceable(saved: &File, access: DestinationAccess) -> io::Result<Option<Self>> {
        access.check(saved)?;
        let state = Self::read(saved)?;
        Ok((state.admission(access) == FileAdmission::Replace).then_some(state))
    }

    const fn admission(&self, access: DestinationAccess) -> FileAdmission {
        if self.links > 1 {
            if self.mode & 0o222 == 0 {
                return FileAdmission::KeepMatching;
            }
            if matches!(access, DestinationAccess::Private) {
                return FileAdmission::Reject;
            }
        }
        FileAdmission::Replace
    }

    pub(super) const fn replacement_mode(
        &self,
        mode: u32,
        preserve_source_mode: bool,
        access: DestinationAccess,
    ) -> u32 {
        if preserve_source_mode {
            mode
        } else {
            let retained = match access {
                DestinationAccess::OwnerAndGroup => 0o075,
                DestinationAccess::OwnerOnlyWrite | DestinationAccess::Private => 0o055,
            };
            mode | (self.mode & retained)
        }
    }

    pub(super) fn prepare_replacement(&self, incoming: &File, mode: u32) -> io::Result<()> {
        let metadata = incoming.metadata()?;
        let group_changed = metadata.gid() != self.group.as_raw();
        if group_changed {
            fchown(incoming, None, Some(self.group))?;
        }
        let mode_changed = file_mode(&metadata) != mode;
        if mode_changed {
            incoming.set_permissions(Permissions::from_mode(mode))?;
        }
        if group_changed || mode_changed {
            incoming.sync_all()?;
        }
        Ok(())
    }
}

#[derive(PartialEq)]
enum FileAdmission {
    KeepMatching,
    Replace,
    Reject,
}

pub(super) fn file_mode(metadata: &Metadata) -> u32 {
    metadata.mode() & 0o7777
}

#[derive(Default)]
pub(super) struct FileUnlinks(HashMap<Identity, ObservedUnlink>);

struct ObservedUnlink {
    original: FileState,
    current: FileState,
}

impl FileUnlinks {
    pub(super) fn expected(&self, original: FileState) -> FileState {
        self.0
            .get(&original.identity)
            .filter(|unlink| unlink.original == original)
            .map_or(original, |unlink| unlink.current)
    }

    pub(super) fn record(&mut self, file: &File, original: FileState, before: FileState) {
        if before.links <= 1 {
            return;
        }
        // A rename removes one name from the old inode and can change its ctime.
        if let Ok(current) = FileState::read(file)
            && current
                == (FileState {
                    links: before.links - 1,
                    changed: current.changed,
                    ..before
                })
        {
            self.0
                .insert(original.identity, ObservedUnlink { original, current });
        }
    }
}
