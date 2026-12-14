//! Verify staged trees before making changes to a destination.

use super::metadata::UnixMode;
use super::{DanglingLinks, DeferredModes, Identity, TreeUsage};
use file::FileState;
use stage::StageDirectory;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, ErrorKind};
use std::sync::Arc;

mod access;
mod commit;
mod compare;
mod file;
mod modes;
mod recovery;
mod stage;
mod unix;

pub use access::DestinationAccess;
pub use commit::{BatchCommit, CommitError, PublishedEntries};
pub use recovery::{RecoveryIdentity, StageRecord, StageRecovery, recover_stages};
pub use stage::{EntryType, Stage, TreeBudget, check_space, existing, same_directory};
pub(super) use unix::create_stage_file;
pub use unix::{Directory, open_child};

/// The process that retains staged items until it can publish the whole batch.
pub enum BatchReceiver {
    /// Accept uploads, including private copies with their own leases and parents.
    Publisher,
    /// Save downloads under one local directory.
    Client,
}

impl BatchReceiver {
    /// Request enough descriptors to prepare one batch before publication.
    ///
    /// # Errors
    /// Returns an error if the system refuses to raise the soft limit.
    pub fn reserve_descriptors(self, items: usize) -> io::Result<()> {
        const STAGE: u64 = 1;
        const MERGE_DIRECTORIES: u64 = 2;
        const LEASE_AND_PRIVATE_PARENT: u64 = 2;
        const RUNTIME_AND_TREE_WALK: u64 = 512;

        let per_item = match self {
            Self::Publisher => STAGE + MERGE_DIRECTORIES + LEASE_AND_PRIVATE_PARENT,
            Self::Client => STAGE + MERGE_DIRECTORIES,
        };
        crate::reserve_file_descriptors(per_item * items as u64 + RUNTIME_AND_TREE_WALK)
    }
}

/// A payload and the stage that owns its temporary names.
pub struct Staged {
    entry: TreeEntry,
    name: OsString,
    modes: DeferredModes,
    stage: Arc<StageDirectory>,
    usage: TreeUsage,
    dangling: DanglingLinks,
}

/// A publication operation selected by the receiver.
#[derive(Clone, Copy)]
pub enum Publication {
    /// Require a vacant name.
    Create,
    /// Replace a regular file or create it at a vacant name.
    ReplaceFile,
    /// Keep matching files and add missing entries.
    Reconcile,
    /// Update files, symbolic links and requested directory modes, and add missing entries.
    Refresh,
}

/// A checked publication and the handles needed to perform it.
pub struct Prepared {
    change: ItemChange,
    directory_mode: Option<UnixMode>,
    source: OsString,
    stage: Arc<StageDirectory>,
    target: Arc<Directory>,
    name: OsString,
    access: DestinationAccess,
}

enum ItemChange {
    Keep,
    Create(TreeEntry),
    Replace(FileState),
    Merge(MergePlan),
}

struct MergePlan {
    source: Directory,
    destination: Directory,
    expected: Identity,
    changes: Vec<TreeChange>,
    dangling: DanglingLinks,
}

enum TreeChange {
    Add(Addition),
    Replace(OsString, Replacement),
    InDirectory(OsString, Identity, Vec<Self>),
    SetDirectoryMode(modes::DirectoryModeChange),
}

struct Addition {
    name: OsString,
    mode: Option<UnixMode>,
}

enum Replacement {
    File(FileState),
    Link(unix::LinkState),
}

struct Comparison<'a> {
    refresh: bool,
    modes: &'a DeferredModes,
    access: DestinationAccess,
    canceled: &'a dyn Fn() -> bool,
}

enum TreeEntry {
    File(File),
    Directory(Directory),
    Link(unix::LinkState),
}

enum Rename<'a> {
    Create {
        published: &'a mut PublishedEntries,
        directory: Option<(UnixMode, &'a Directory)>,
    },
    Replace,
}

fn conflict() -> io::Error {
    io::Error::new(ErrorKind::AlreadyExists, "The destination contents differ")
}
