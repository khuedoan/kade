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

impl Transfer<'_> {
    /// Stage and check the whole batch before publication.
    ///
    /// # Errors
    /// Rejects unsafe paths, conflicting destinations, cancellation and failed transfers.
    pub fn copy<C: Future<Output = ()>>(
        self,
        observe: impl FnMut(CopyEvent<'_>),
        cancel: impl FnOnce() -> io::Result<C>,
    ) -> Result<Vec<PathBuf>> {
        let count = match self {
            Self::Upload(items, _) => items.len(),
            Self::Relay(_, items, _) => items.len(),
            Self::Download(_, items, _) | Self::Block(_, _, items, _) => items.items.len(),
            Self::Bytes(items, _) => items.len(),
        };
        if !(1..=super::MAX_BATCH_ITEMS).contains(&count) {
            return Err(Error::BatchSize);
        }

        let mut batch = Vec::with_capacity(count);
        let options = match self {
            Self::Upload(items, options) => {
                batch.extend(items.iter().map(|&(path, to)| Item::Upload(path, to)));
                options
            }
            Self::Relay(client, items, options) => {
                batch.extend(
                    items
                        .iter()
                        .map(|&(from, to)| Item::Relay(MachineFile::literal(client, from), to)),
                );
                options
            }
            Self::Download(client, targets, options) => {
                batch.extend(targets.items.iter().map(|&(from, path)| {
                    Item::Download(
                        Source::Machine(MachineFile::literal(client, from)),
                        path,
                        targets.access,
                    )
                }));
                options
            }
            Self::Block(host, block, targets, mode) => {
                batch.extend(targets.items.iter().map(|&(from, path)| {
                    Item::Download(Source::Block(host, block, from), path, targets.access)
                }));
                CopyOptions::Files(mode, CopyPermissions::Private)
            }
            Self::Bytes(items, client) => {
                batch.extend(
                    items
                        .iter()
                        .map(|&(name, bytes)| Item::Bytes(name, bytes, client)),
                );
                CopyOptions::Files(FileCopyMode::New, CopyPermissions::Private)
            }
        };
        Item::copy(&batch, options, observe, cancel)
    }
}

impl Item<'_> {
    fn copy<C: Future<Output = ()>>(
        batch: &[Self],
        options: CopyOptions,
        mut observe: impl FnMut(CopyEvent<'_>),
        cancel: impl FnOnce() -> io::Result<C>,
    ) -> Result<Vec<PathBuf>> {
        let items = batch.len();
        for (index, entry) in batch.iter().enumerate() {
            if let Err(error) = entry.check(options) {
                observe(CopyEvent::Started(index));
                return Err(error);
            }
        }

        let client = batch.iter().find_map(|entry| match entry {
            Self::Upload(_, to) | Self::Relay(_, to) => Some(to.client()),
            Self::Bytes(_, _, to) => Some(*to),
            Self::Download(Source::Machine(from), ..) => Some(from.client),
            Self::Download(Source::Block(host, ..), ..) => host.remote_client().map(AsRef::as_ref),
        });
        let local;
        let runtime = if let Some(client) = client {
            client.device().runtime()
        } else {
            local = Builder::new_current_thread().enable_all().build()?;
            &local
        };
        let canceled = {
            let _guard = runtime.enter();
            cancel()?
        };
        let mut events = Events {
            items,
            observe: &mut observe,
        };
        let paths = if let Self::Download(_, first, access) = batch[0] {
            let batch = Downloads::try_new(first, access, batch)?;
            runtime.block_on(batch.copy(options, &mut events, canceled))?
        } else {
            let batch = upload::Batch::try_new(batch, options.mode())?;
            runtime.block_on(batch.copy(
                options.recursive(),
                options.attributes(),
                &mut events,
                canceled,
            ))?
        };
        for path in &paths {
            observe(CopyEvent::Saved(path));
        }
        Ok(paths)
    }

    fn check(self, options: CopyOptions) -> Result<()> {
        if options.attributes() != CopyAttributes::default()
            && matches!(
                self,
                Self::Bytes(..)
                    | Self::Upload(_, RemoteTarget::Private(_))
                    | Self::Relay(_, RemoteTarget::Private(_))
                    | Self::Download(Source::Block(..), ..)
            )
        {
            return Err(if options.attributes().links == CopyLinks::AllowExternal {
                Error::ExternalLinks
            } else {
                Error::PreserveMode
            });
        }
        match self {
            Self::Upload(_, RemoteTarget::Named { path, .. })
            | Self::Relay(_, RemoteTarget::Named { path, .. }) => {
                CopyPath::parse(path)?;
            }
            Self::Download(..)
            | Self::Upload(_, RemoteTarget::PrivateCopy(..))
            | Self::Relay(_, RemoteTarget::PrivateCopy(..)) => (),
            _ if options.mode() == WriteMode::ReplaceFile => return Err(Error::Replace),
            _ => (),
        }

        match self {
            Self::Upload(path, _) => {
                entry_name(path)?;
            }
            Self::Bytes(name, bytes, _) => {
                CopyName::parse(name)?;
                TransferLimit::Clipboard.validate(bytes.len() as u64)?;
            }
            Self::Download(origin, ..) => match origin {
                Source::Block(_, _, source) => {
                    relative_path(source).ok_or(Error::BlockPath)?;
                }
                Source::Machine(from) => {
                    CopyPath::parse(from.path.trim_end_matches('/'))?;
                }
            },
            Self::Relay(from, _) => {
                CopyPath::parse(from.path.trim_end_matches('/'))?;
                CopyName::from_source_path(from.path)?;
            }
        }
        Ok(())
    }
}

impl<'a> RemoteTarget<'a> {
    const fn client(self) -> &'a Client {
        match self {
            Self::Private(client) | Self::PrivateCopy(client, _) | Self::Named { client, .. } => {
                client
            }
        }
    }
}

struct Events<'a, F> {
    items: usize,
    observe: &'a mut F,
}

impl<F: FnMut(CopyEvent<'_>)> Events<'_, F> {
    fn start(&mut self, index: usize) {
        (self.observe)(CopyEvent::Started(index));
    }

    fn progress(&mut self, index: usize) -> impl FnMut(u64, u64) + '_ {
        move |done, total| {
            (self.observe)(CopyEvent::Progress {
                index,
                items: self.items,
                done,
                total,
            });
        }
    }
}

#[expect(
    clippy::future_not_send,
    reason = "The synchronous copy caller owns the progress and cancel callbacks"
)]
async fn check_batch<T, C, F>(
    items: &[T],
    operation: &'static str,
    events: &mut Events<'_, impl FnMut(CopyEvent<'_>)>,
    mut canceled: Pin<&mut C>,
    mut check: impl FnMut(&T) -> F,
) -> Result<CopyBudget>
where
    C: Future<Output = ()>,
    F: Future<Output = Result<u64>>,
{
    let mut budget = CopyBudget::default();
    for (index, item) in items.iter().enumerate() {
        let checked = super::stage(operation, canceled.as_mut(), check(item))
            .await
            .and_then(|size| budget.reserve(size).map_err(Error::from));
        if let Err(error) = checked {
            events.start(index);
            return Err(error);
        }
    }
    Ok(budget)
}

struct DownloadItem<'a> {
    source: Source<'a>,
    path: PathBuf,
    name: OsString,
}

struct Downloads<'a> {
    root: Arc<local::Root>,
    items: Vec<DownloadItem<'a>>,
}

impl<'a> Downloads<'a> {
    fn try_new(first: &Path, access: DestinationAccess, batch: &[Item<'a>]) -> Result<Self> {
        let root = Arc::new(local::Root::open(&path::absolute(first)?, access)?);
        let mut items = Vec::with_capacity(batch.len());
        for &entry in batch {
            let Item::Download(source, path, _) = entry else {
                return Err(Error::BatchDestination);
            };
            let path = path::absolute(path)?;
            let name = root.name(&path)?;
            items.push(DownloadItem { source, path, name });
        }
        Ok(Self { root, items })
    }

    async fn copy<C: Future<Output = ()>>(
        self,
        options: CopyOptions,
        events: &mut Events<'_, impl FnMut(CopyEvent<'_>)>,
        canceled: C,
    ) -> Result<Vec<PathBuf>> {
        tokio::pin!(canceled);
        let planned = check_batch(&self.items, "Download", events, canceled.as_mut(), |item| {
            let source = item.source;
            async move {
                match source {
                    Source::Machine(from) => {
                        from.check(options.recursive(), options.download_mode())
                            .await
                    }
                    Source::Block(host, block, path) => {
                        super::block::check(host, block, path).await
                    }
                }
            }
        })
        .await?;
        self.root.check_targets(
            self.items.iter().map(|item| item.name.as_os_str()),
            options.mode(),
            planned,
        )?;

        let mut incoming = Vec::with_capacity(self.items.len());
        let mut budget = CopyBudget::default();
        let mut trees = TreeBudget::default();
        for (index, item) in self.items.into_iter().enumerate() {
            events.start(index);
            self.root.check()?;
            let stage = Arc::new(self.root.stage()?);
            let staged = Box::pin(item.source.receive(
                stage,
                options,
                &mut budget,
                events.progress(index),
                canceled.as_mut(),
            ))
            .await?;
            trees.reserve(&staged)?;
            incoming.push((item, staged));
        }

        let mut checked = Vec::with_capacity(incoming.len());
        for (item, staged) in incoming {
            let root = Arc::clone(&self.root);
            let work = CopyTask::spawn(move |canceled| {
                root.prepare(staged, item.name, options.mode(), canceled)
            });
            let prepared = super::stage("Download", canceled.as_mut(), async { work.await? })
                .await
                .map_err(|source| {
                    publication_error(item.path.clone(), PublishedEntries::default(), source)
                })?;
            checked.push((prepared, item.path));
        }
        super::stage("Download", canceled, future::ready(Ok(()))).await?;

        let mut paths = Vec::with_capacity(checked.len());
        let mut batch = BatchCommit::default();
        for (item, mut path) in checked {
            self.root
                .check()
                .map_err(|error| publication_error(path.clone(), batch.published(), error))?;
            if let Err(error) = batch.publish(item) {
                let (published, entry, cause) = error.into_parts();
                path.extend(entry.components());
                return Err(publication_error(path, published, cause.into()));
            }
            paths.push(path);
        }
        Ok(paths)
    }
}

fn publication_error(path: PathBuf, published: PublishedEntries, source: Error) -> Error {
    Error::DownloadPublication {
        path,
        published,
        source: Box::new(source),
    }
}

fn entry_name(path: &Path) -> Result<CopyName<'_>> {
    Ok(CopyName::parse(
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or(TransferError::Name)?,
    )?)
}

impl Source<'_> {
    async fn receive<C: Future<Output = ()>>(
        self,
        stage: Arc<Stage>,
        options: CopyOptions,
        budget: &mut CopyBudget,
        progress: impl FnMut(u64, u64),
        mut canceled: Pin<&mut C>,
    ) -> Result<Staged> {
        let (file, attributes, received) = match self {
            Self::Block(host, block, source) => {
                let mut file = File::from_std(stage.payload()?);
                let work = super::block::receive(host, block, source, &mut file, budget, progress);
                let received = super::stage("Download", canceled.as_mut(), work).await;
                (file, None, received)
            }
            Self::Machine(from) => {
                let open = from.open(options.recursive(), options.download_mode());
                let mut item = super::stage("Download", canceled.as_mut(), open).await?;
                budget.reserve(item.size)?;
                let attributes = match item.contents {
                    Contents::Directory(policy) => {
                        let size = ArchiveSize::try_new(item.size, TransferLimit::Tree.bytes())?;
                        let folder = receive_folder(
                            &mut item.recv,
                            stage,
                            size,
                            policy,
                            progress,
                            canceled.as_mut(),
                        )
                        .await?
                        .ok_or(Error::Canceled("Download"))?;
                        return super::stage("Download", canceled, async {
                            finish_download(&mut item.recv).await?;
                            Ok(folder)
                        })
                        .await;
                    }
                    Contents::File(attributes) => attributes,
                };

                let mut file = File::from_std(stage.payload()?);
                let received = super::stage("Download", canceled.as_mut(), async {
                    Ok(receive_contents(&mut item.recv, item.size, &mut file, progress).await?)
                })
                .await;
                (file, attributes, received)
            }
        };

        let file = finish_file(file).await;
        received?;
        let file = file?;
        let finish = CopyTask::spawn(move |canceled| {
            stage.finish_file(file, attributes, TransferLimit::File.bytes(), canceled)
        });
        super::stage("Download", canceled, async { Ok(finish.await??) }).await
    }
}
