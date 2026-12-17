//! Upload, download, relay and preview files on connected machines.

pub use kade_protocol::filesystem::{
    CopyAttributes, CopyLinks, CopyPermissions, MAX_BATCH_ITEMS, SelectedPaths, SelectionMode,
    SelectionSyntax,
};

mod block;
mod native;
pub use native::{
    CopyEvent, CopyOptions, FileCopyMode, LocalTargets, RemoteTarget, Transfer, TreeCopyMode,
};
#[cfg(test)]
mod tests;

use crate::connection::{Client, PeerId};
mod error;
pub use error::FileError;
use error::{FileError as Error, Result};
use kade_paths::transfer::{
    ArchivePolicy, Contents, FileMetadata, LinkPolicy, MetadataPolicy, SourceLimits,
};
use kade_protocol::filesystem::{
    BRACKET_SELECTION_SERVICE, CopyPath, DIRECTORY_REPLY, DOWNLOAD_CHECK_SERVICE, DOWNLOAD_SERVICE,
    DownloadHeader, DownloadMode, EXACT_SELECTION_REPLY, FILE_SELECTION_SERVICE, FileHeader,
    MAX_RECEIPT, MAX_SELECTION_REPLY, PREVIEW_SERVICE, TransferLimit, UPLOAD_SERVICE, copy_path,
    host_path,
};
use kade_transport::iroh::service::{Refusal, open_service};
use kade_transport::iroh::transfer::{
    IDLE_TIMEOUT, PREPARE_TIMEOUT, abort_transfer, receive_contents,
};
use kade_transport::iroh::{self, Connection, OPEN_TIMEOUT, RecvStream, SendStream};
use std::future;
use std::time::Duration;
use tokio::time;

const SOURCE_LIMITS: SourceLimits = SourceLimits {
    file: TransferLimit::File.bytes(),
    tree: TransferLimit::Tree.bytes(),
};

const fn metadata_policy(permissions: CopyPermissions) -> MetadataPolicy {
    match permissions {
        CopyPermissions::Private => MetadataPolicy::PrivateMode,
        CopyPermissions::PreserveMode => MetadataPolicy::PreserveMode,
    }
}

const fn archive_policy(attributes: CopyAttributes) -> ArchivePolicy {
    let links = match attributes.links {
        CopyLinks::Internal => LinkPolicy::Internal,
        CopyLinks::AllowExternal => LinkPolicy::AllowExternal,
    };
    ArchivePolicy::Copy(metadata_policy(attributes.permissions), links)
}

async fn stage<T>(
    operation: &'static str,
    stop: impl Future<Output = ()>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::pin!(stop);
    let staged = tokio::select! {
        biased;
        () = &mut stop => return Err(Error::Canceled(operation)),
        result = work => result?,
    };

    // The last progress callback can request cancellation in the same poll that finishes the work.
    tokio::select! {
        biased;
        () = stop => Err(Error::Canceled(operation)),
        () = future::ready(()) => Ok(staged),
    }
}

#[derive(Clone, Copy)]
enum FileService {
    Preview,
    Download,
    DownloadCheck,
    Upload,
    Selection(SelectionSyntax),
}

impl FileService {
    async fn open(
        self,
        peer: &PeerId,
        connect: impl Future<Output = crate::Result<Connection>>,
    ) -> Result<(Connection, SendStream, RecvStream)> {
        let (service, operation, timeout) = match self {
            Self::Preview => (
                PREVIEW_SERVICE,
                "preview",
                "Timed out opening a Kade preview",
            ),
            Self::Download => (
                DOWNLOAD_SERVICE,
                "download",
                "Timed out opening a Kade download",
            ),
            Self::DownloadCheck => (
                DOWNLOAD_CHECK_SERVICE,
                "copy source check",
                "Timed out opening a Kade copy source check",
            ),
            Self::Upload => (UPLOAD_SERVICE, "upload", "Timed out opening a Kade upload"),
            Self::Selection(SelectionSyntax::Wildcard) => (
                FILE_SELECTION_SERVICE,
                "file selection",
                "Timed out opening Kade file selection",
            ),
            Self::Selection(SelectionSyntax::PreferBracketNames) => (
                BRACKET_SELECTION_SERVICE,
                "bracketed source selection",
                "Timed out opening Kade file selection",
            ),
        };
        time::timeout(OPEN_TIMEOUT, async {
            let connection = connect.await?;
            match open_service(&connection, &[service]).await {
                Err(iroh::Error::Refused(Refusal::Unavailable))
                    if !matches!(self, Self::Preview) =>
                {
                    Err(Error::CopyService {
                        peer: peer.clone(),
                        operation,
                    })
                }
                streams => {
                    let (send, recv) = streams.map_err(crate::Error::from)?;
                    Ok((connection, send, recv))
                }
            }
        })
        .await
        .map_err(|source| Error::Timeout(timeout, source))?
    }
}

/// Wildcard selection on a publisher that admitted copy preflight.
pub struct FileSelection<'a> {
    client: &'a Client,
    connection: Connection,
}

impl Client {
    async fn file_service(
        &self,
        service: FileService,
    ) -> Result<(Connection, SendStream, RecvStream)> {
        service
            .open(self.target_id(), Box::pin(self.connection()))
            .await
    }

    /// Report each chunk in bytes. Cancellation stops the read.
    ///
    /// # Errors
    /// Returns an error for an invalid path, an oversized preview, cancellation or a failed transfer.
    pub fn preview_file(
        &self,
        source: &str,
        progress: impl FnMut(u64, u64),
        cancel: impl Future<Output = ()>,
    ) -> Result<Vec<u8>> {
        let source = host_path(source)?;

        self.device()
            .runtime()
            .block_on(stage("Preview", cancel, self.preview(source, progress)))
    }

    async fn preview(&self, source: &[u8], progress: impl FnMut(u64, u64)) -> Result<Vec<u8>> {
        let Download { mut recv, size, .. } = self
            .open_download(source, false, DownloadMode::Read)
            .await?;
        let mut contents = Vec::with_capacity(usize::try_from(size)?);
        receive_contents(&mut recv, size, &mut contents, progress).await?;
        Ok(contents)
    }

    async fn open_download(
        &self,
        source: &[u8],
        recursive: bool,
        mode: DownloadMode,
    ) -> Result<Download> {
        let service = if mode == DownloadMode::Read {
            FileService::Preview
        } else {
            FileService::Download
        };
        let mut recv = self
            .request_download(service, source, recursive, mode)
            .await?;
        let timeout = if recursive {
            PREPARE_TIMEOUT
        } else {
            IDLE_TIMEOUT
        };
        let folder = match download_reply(&mut recv, timeout).await? {
            0 => false,
            DIRECTORY_REPLY if recursive => true,
            _ => return Err(Error::DownloadResponse),
        };

        let mut length = [0; 8];
        time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut length)).await??;
        let size = u64::from_be_bytes(length);
        let limit = match (mode, folder) {
            (DownloadMode::Read, false) => TransferLimit::Preview,
            (DownloadMode::Read, true) => return Err(Error::DownloadResponse),
            (_, true) => TransferLimit::Tree,
            (_, false) => TransferLimit::File,
        };
        limit.validate(size)?;

        let archive = match mode {
            DownloadMode::Copy(attributes) => archive_policy(attributes),
            DownloadMode::Read => ArchivePolicy::Plain,
            DownloadMode::Checked => ArchivePolicy::Private,
        };
        let policy = archive.file_metadata();
        let contents = if folder {
            Contents::Directory(archive)
        } else if policy == MetadataPolicy::Discard {
            Contents::File(None)
        } else {
            let mut bytes = [0; FileHeader::LEN];
            time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut bytes)).await??;
            let header = FileHeader::decode(bytes)?;
            Contents::File(Some(FileMetadata::from_wire(
                policy,
                header.mode(),
                header.modified_ns,
            )?))
        };
        Ok(Download {
            recv,
            size,
            contents,
        })
    }

    async fn check_download(
        &self,
        source: &[u8],
        recursive: bool,
        mode: DownloadMode,
    ) -> Result<u64> {
        let mut recv = self
            .request_download(FileService::DownloadCheck, source, recursive, mode)
            .await?;
        if download_reply(&mut recv, PREPARE_TIMEOUT).await? != 0 {
            return Err(Error::DownloadResponse);
        }
        let mut size = [0; 8];
        time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut size)).await??;
        time::timeout(IDLE_TIMEOUT, recv.expect_end()).await??;
        Ok(u64::from_be_bytes(size))
    }

    async fn request_download(
        &self,
        service: FileService,
        path: &[u8],
        recursive: bool,
        mode: DownloadMode,
    ) -> Result<RecvStream> {
        let header = DownloadHeader {
            path_len: path.len(),
            recursive,
            mode,
        };
        let (_, mut send, recv) = self.file_service(service).await?;
        time::timeout(IDLE_TIMEOUT, async {
            send.write_all(&header.encode()?).await?;
            send.write_all(path).await?;
            send.finish()?;
            Ok::<_, Error>(())
        })
        .await??;
        Ok(recv)
    }

    /// Check that the publisher supports copy preflight before selecting paths.
    ///
    /// # Errors
    /// Returns errors for service refusal, failed connections or cancellation.
    pub fn file_selection(&self, cancel: impl Future<Output = ()>) -> Result<FileSelection<'_>> {
        self.device()
            .runtime()
            .block_on(stage("Selection", cancel, async {
                Ok(FileSelection {
                    client: self,
                    connection: self.selection_connection().await?,
                })
            }))
    }

    async fn selection_connection(&self) -> Result<Connection> {
        let (connection, mut probe, _) = self.file_service(FileService::DownloadCheck).await?;
        abort_transfer(&mut probe);
        Ok(connection)
    }
}

async fn download_reply(recv: &mut RecvStream, timeout: Duration) -> Result<u8> {
    let mut status = [0];
    time::timeout(timeout, recv.read_exact(&mut status)).await??;
    if status[0] == 1 {
        let message = time::timeout(IDLE_TIMEOUT, recv.read_bounded(MAX_RECEIPT)).await??;
        return Err(Error::Rejected(
            String::from_utf8_lossy(&message).into_owned(),
        ));
    }
    Ok(status[0])
}

impl FileSelection<'_> {
    /// Resolve a source path or wildcard on the publisher.
    ///
    /// # Errors
    /// Fails if the publisher rejects the pattern, the match count exceeds the limit, or the
    /// caller cancels the request.
    pub fn select(
        &self,
        pattern: &str,
        syntax: SelectionSyntax,
        mode: SelectionMode,
        recursive: bool,
        limit: usize,
        cancel: impl Future<Output = ()>,
    ) -> Result<SelectedPaths> {
        CopyPath::parse(pattern)?;
        if !(1..=MAX_BATCH_ITEMS).contains(&limit) {
            return Err(Error::BatchSize);
        }
        self.client
            .device()
            .runtime()
            .block_on(stage("Selection", cancel, async {
                let (_, mut send, mut recv) = FileService::Selection(syntax)
                    .open(
                        self.client.target_id(),
                        future::ready(Ok(self.connection.clone())),
                    )
                    .await?;
                let header = DownloadHeader {
                    path_len: pattern.len(),
                    recursive,
                    mode: DownloadMode::Read,
                };
                let count = mode.encode(limit)?;
                send.write_all(&header.encode()?).await?;
                send.write_all(&count).await?;
                send.write_all(pattern.as_bytes()).await?;
                send.finish()?;
                let reply =
                    time::timeout(IDLE_TIMEOUT, recv.read_bounded(MAX_SELECTION_REPLY)).await??;
                selection_reply(&reply, limit, syntax, mode)
            }))
    }
}

fn selection_reply(
    reply: &[u8],
    limit: usize,
    syntax: SelectionSyntax,
    mode: SelectionMode,
) -> Result<SelectedPaths> {
    if let Some((&1, message)) = reply.split_first() {
        return Err(Error::Rejected(
            String::from_utf8_lossy(message).into_owned(),
        ));
    }
    let [status, hi, lo, payload @ ..] = reply else {
        return Err(Error::DownloadResponse);
    };
    let exact = match (*status, syntax, mode) {
        (0, _, SelectionMode::ResolveParent)
        | (EXACT_SELECTION_REPLY, SelectionSyntax::PreferBracketNames, _) => true,
        (0, _, _) => false,
        _ => return Err(Error::DownloadResponse),
    };
    let count = usize::from(u16::from_be_bytes([*hi, *lo]));
    if !(1..=limit).contains(&count) {
        return Err(Error::BatchSize);
    }
    let mut paths = Vec::with_capacity(count);
    let mut rest = payload;
    for _ in 0..count {
        let [hi, lo, body @ ..] = rest else {
            return Err(Error::DownloadResponse);
        };
        let length = usize::from(u16::from_be_bytes([*hi, *lo]));
        let (path, remaining) = body
            .split_at_checked(length)
            .ok_or(Error::DownloadResponse)?;
        paths.push(copy_path(str::from_utf8(path)?)?.to_owned());
        rest = remaining;
    }
    if !rest.is_empty() {
        return Err(Error::DownloadResponse);
    }
    if exact {
        let [path] = paths.try_into().map_err(|_| Error::DownloadResponse)?;
        Ok(SelectedPaths::Exact(path))
    } else {
        Ok(SelectedPaths::Pattern(paths))
    }
}

struct Download {
    recv: RecvStream,
    size: u64,
    contents: Contents,
}
