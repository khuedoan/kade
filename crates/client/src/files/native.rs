use super::{CopyAttributes, CopyLinks, CopyPermissions, Download, Error, Result};
use crate::connection::Client;
use crate::host::Host;
use kade_paths::directories::relative_path;
use kade_paths::transfer::merge::{
    BatchCommit, DestinationAccess, PublishedEntries, Stage, Staged, TreeBudget,
};
use kade_paths::transfer::{ArchiveSize, Contents};
use kade_protocol::BlockId;
use kade_protocol::filesystem::{
    CopyBudget, CopyKey, CopyLayout, CopyName, CopyPath, DownloadMode, TransferError,
    TransferLimit, WriteMode,
};
use kade_transport::iroh::transfer::{
    CopyTask, finish_download, finish_file, receive_contents, receive_folder,
};
use std::ffi::OsString;
use std::path::{self, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::{future, io};
use tokio::fs::File;
use tokio::runtime::Builder;

mod local;
mod upload;

#[derive(Clone, Copy)]
struct MachineFile<'a> {
    client: &'a Client,
    path: &'a str,
}

impl<'a> MachineFile<'a> {
    #[must_use]
    const fn literal(client: &'a Client, path: &'a str) -> Self {
        Self { client, path }
    }

    async fn open(self, recursive: bool, mode: DownloadMode) -> Result<Download> {
        self.client
            .open_download(self.path.trim_end_matches('/').as_bytes(), recursive, mode)
            .await
    }

    async fn check(self, recursive: bool, mode: DownloadMode) -> Result<u64> {
        self.client
            .check_download(self.path.trim_end_matches('/').as_bytes(), recursive, mode)
            .await
    }
}

/// Where a download reads its source path.
#[derive(Clone, Copy)]
enum Source<'a> {
    Machine(MachineFile<'a>),
    /// A relative path under an open, read-only filesystem block.
    Block(&'a Host, BlockId, &'a str),
}

/// Where a publisher saves an upload.
#[derive(Clone, Copy)]
pub enum RemoteTarget<'a> {
    /// Create a new private directory for this upload.
    Private(&'a Client),
    /// Reconcile an upload at a private path unique to the authenticated device and source.
    PrivateCopy(&'a Client, CopyKey),
    /// Write a named path through an explicit publisher grant.
    Named {
        /// The authorized client for the publisher.
        client: &'a Client,
        /// The requested path on the publisher.
        path: &'a str,
        /// How to interpret an existing destination directory.
        layout: CopyLayout,
    },
}

/// One file or directory to copy. Each host requires an independently authorized client.
#[derive(Clone, Copy)]
enum Item<'a> {
    Upload(&'a Path, RemoteTarget<'a>),
    /// Copy in-memory data, such as a clipboard image, into a new private directory.
    Bytes(&'a str, &'a [u8], &'a Client),
    Download(Source<'a>, &'a Path, DestinationAccess),
    Relay(MachineFile<'a>, RemoteTarget<'a>),
}

/// Remote names and local destinations with one access rule for the batch.
#[derive(Clone, Copy)]
pub struct LocalTargets<'a> {
    items: &'a [(&'a str, &'a Path)],
    access: DestinationAccess,
}

impl<'a> LocalTargets<'a> {
    /// Require ordinary local access checks.
    #[must_use]
    pub const fn new(items: &'a [(&'a str, &'a Path)]) -> Self {
        Self {
            items,
            access: DestinationAccess::OwnerOnlyWrite,
        }
    }

    /// Also accept owned destinations writable by one of this account's groups.
    #[must_use]
    pub const fn group_writable(items: &'a [(&'a str, &'a Path)]) -> Self {
        Self {
            items,
            access: DestinationAccess::OwnerAndGroup,
        }
    }
}

/// One direction and source kind for a copy operation.
#[derive(Clone, Copy)]
pub enum Transfer<'a> {
    /// Send local paths to a publisher.
    Upload(&'a [(&'a Path, RemoteTarget<'a>)], CopyOptions),
    /// Send paths between publishers through this device.
    Relay(&'a Client, &'a [(&'a str, RemoteTarget<'a>)], CopyOptions),
    /// Save publisher paths at local paths.
    Download(&'a Client, LocalTargets<'a>, CopyOptions),
    /// Save files from a single filesystem block at local paths.
    Block(&'a Host, BlockId, LocalTargets<'a>, FileCopyMode),
    /// Send in-memory files to a new private directory on a publisher.
    Bytes(&'a [(&'a str, &'a [u8])], &'a Client),
}

/// Choose a publication mode for regular files.
#[derive(Clone, Copy)]
pub enum FileCopyMode {
    /// Require a new destination.
    New,
    /// Accept an exact retry.
    Reconcile,
    /// Allow regular files to replace existing regular files.
    ReplaceFile,
}

/// Choose a publication mode for a recursive copy.
#[derive(Clone, Copy)]
pub enum TreeCopyMode {
    /// Require a new destination.
    New,
    /// Accept an exact retry and keep unrelated entries.
    Reconcile,
    /// Update differing files and links and keep unrelated entries.
    Refresh,
}

/// Select the allowed publication modes for files or trees.
#[derive(Clone, Copy)]
pub enum CopyOptions {
    /// Copy regular files.
    Files(FileCopyMode, CopyPermissions),
    /// Include directory contents.
    Recursive(TreeCopyMode, CopyAttributes),
}

impl CopyOptions {
    /// Copy into new paths, with optional support for directories.
    #[must_use]
    pub const fn new(recursive: bool) -> Self {
        if recursive {
            Self::Recursive(
                TreeCopyMode::New,
                CopyAttributes {
                    permissions: CopyPermissions::Private,
                    links: CopyLinks::Internal,
                },
            )
        } else {
            Self::Files(FileCopyMode::New, CopyPermissions::Private)
        }
    }

    /// Whether the operation includes directory contents.
    #[must_use]
    pub const fn recursive(self) -> bool {
        matches!(self, Self::Recursive(..))
    }

    const fn attributes(self) -> CopyAttributes {
        match self {
            Self::Files(_, permissions) => CopyAttributes {
                permissions,
                links: CopyLinks::Internal,
            },
            Self::Recursive(_, attributes) => attributes,
        }
    }

    const fn mode(self) -> WriteMode {
        match self {
            Self::Files(FileCopyMode::New, _) | Self::Recursive(TreeCopyMode::New, _) => {
                WriteMode::New
            }
            Self::Files(FileCopyMode::Reconcile, _)
            | Self::Recursive(TreeCopyMode::Reconcile, _) => WriteMode::Reconcile,
            Self::Files(FileCopyMode::ReplaceFile, _) => WriteMode::ReplaceFile,
            Self::Recursive(TreeCopyMode::Refresh, _) => WriteMode::Refresh,
        }
    }

    fn download_mode(self) -> DownloadMode {
        let attributes = self.attributes();
        if attributes == CopyAttributes::default() && self.mode() == WriteMode::New {
            DownloadMode::Checked
        } else {
            DownloadMode::Copy(attributes)
        }
    }
}

/// A copy event reported while the operation runs.
pub enum CopyEvent<'a> {
    /// The index of the item about to start.
    Started(usize),
    /// Bytes transferred for the current item.
    Progress {
        /// Zero-based index of the item.
        index: usize,
        /// Number of items.
        items: usize,
        /// Bytes transferred.
        done: u64,
        /// Bytes expected.
        total: u64,
    },
    /// A destination in a successfully published batch.
    Saved(&'a Path),
}
