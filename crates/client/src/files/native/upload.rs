use super::{
    Client, CopyEvent, CopyKey, CopyLayout, Download, Error, Events, Item as Transfer, MachineFile,
    RemoteTarget, Result, WriteMode, check_batch, entry_name,
};
use crate::files::{CopyAttributes, FileService, SOURCE_LIMITS, archive_policy, stage};
use kade_paths::transfer::{
    ArchivePolicy, Contents, Source as LocalSource, SourceRejection, check_copy_source,
    open_checked,
};
use kade_protocol::filesystem::{
    CopyBudget, CopyName, DownloadMode, FileHeader, MAX_PUBLICATION_REPLY, MAX_RECEIPT,
    NamedUpload, TransferError, TransferLimit, UPLOAD_FAILURE_REPLY, UploadBatchHeader,
    UploadFailure, UploadKind, UploadName, copy_path,
};
use kade_transport::iroh::transfer::{
    CopyTask, IDLE_TIMEOUT, PREPARE_TIMEOUT, abort_transfer, relay_source, write_contents,
    write_source,
};
use kade_transport::iroh::{Error as StreamError, RecvStream, SendStream};
use std::collections::HashSet;
use std::path::{self, Path, PathBuf};
use std::time::Duration;
use std::{io, ptr};
use tokio::time;

#[derive(Clone, Copy)]
enum Source<'a> {
    File(&'a Path),
    Relay(MachineFile<'a>),
    Bytes(&'a str, &'a [u8]),
}

enum Body<'a> {
    Local(LocalSource),
    Relay(Download),
    Bytes(&'a [u8]),
}

impl Body<'_> {
    const fn size(&self) -> u64 {
        match self {
            Self::Local(source) => source.size(),
            Self::Relay(item) => item.size,
            Self::Bytes(bytes) => bytes.len() as u64,
        }
    }

    const fn contents(&self) -> Contents {
        match self {
            Self::Local(source) => source.contents(),
            Self::Relay(item) => item.contents,
            Self::Bytes(_) => Contents::File(None),
        }
    }
}

struct Upload<'a> {
    name: UploadName<'a>,
    body: Body<'a>,
}

impl Upload<'_> {
    async fn send(
        self,
        key: Option<CopyKey>,
        send: &mut SendStream,
        recv: &mut RecvStream,
        budget: &mut CopyBudget,
        progress: impl FnMut(u64, u64),
    ) -> Result<()> {
        let size = self.body.size();
        budget.reserve(size)?;
        let prefix = self.name.prefix(size)?;
        send_phase(recv, IDLE_TIMEOUT, async {
            if let Some(key) = key {
                write(send, &key.0).await?;
            }
            write(send, &prefix).await
        })
        .await?;

        send_phase(recv, PREPARE_TIMEOUT, async {
            match self.body {
                Body::Local(source) => write_source(source, send, progress).await?,
                Body::Relay(item) => {
                    let reader = relay_source(item.recv, size);
                    write_contents(reader, size, send, progress).await?;
                }
                Body::Bytes(bytes) => write_contents(bytes, size, send, progress).await?,
            }
            Ok(())
        })
        .await
    }
}

impl<'a> Source<'a> {
    async fn check(self, recursive: bool, attributes: Option<CopyAttributes>) -> Result<u64> {
        match self {
            Self::File(path) => {
                let path = path::absolute(path)?;
                let policy = attributes.map_or(ArchivePolicy::Private, archive_policy);
                CopyTask::spawn(move |canceled| {
                    check_copy_source(&path, recursive, SOURCE_LIMITS, policy, canceled)
                })
                .await?
                .map_err(source_error)
            }
            Self::Relay(from) => {
                from.check(
                    recursive,
                    attributes.map_or(DownloadMode::Checked, DownloadMode::Copy),
                )
                .await
            }
            Self::Bytes(_, bytes) => Ok(bytes.len() as u64),
        }
    }

    async fn open(self, recursive: bool, attributes: Option<CopyAttributes>) -> Result<Upload<'a>> {
        let (name, body) = match self {
            Self::File(path) => {
                let name = entry_name(path)?;
                let path = path::absolute(path)?;
                let policy = attributes.map_or(ArchivePolicy::Private, archive_policy);
                let source = CopyTask::spawn(move |canceled| {
                    open_checked(&path, recursive, SOURCE_LIMITS, policy, canceled)
                })
                .await?
                .map_err(source_error)?;
                (name, Body::Local(source))
            }
            Self::Relay(source) => {
                let name = CopyName::from_source_path(source.path)?;
                let mode = attributes.map_or(DownloadMode::Checked, DownloadMode::Copy);
                (name, Body::Relay(source.open(recursive, mode).await?))
            }
            Self::Bytes(name, bytes) => (CopyName::parse(name)?, Body::Bytes(bytes)),
        };
        let name = match body.contents() {
            Contents::Directory(_) => UploadName::Folder(name),
            Contents::File(metadata) => UploadName::File(
                name,
                metadata
                    .map(|file| FileHeader::try_new(file.mode(), file.modified_ns))
                    .transpose()?,
            ),
        };
        Ok(Upload { name, body })
    }
}

fn source_error(error: io::Error) -> Error {
    match error.get_ref().and_then(|cause| cause.downcast_ref()) {
        Some(SourceRejection::Directory) => Error::File,
        Some(SourceRejection::FileSize(_)) => TransferError::Size(TransferLimit::File).into(),
        Some(SourceRejection::TreeSize(_)) => TransferError::Size(TransferLimit::Tree).into(),
        Some(SourceRejection::Kind) | None => error.into(),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Target<'a> {
    Private,
    Keyed,
    Named { path: &'a str, layout: CopyLayout },
}

struct Item<'a> {
    source: Source<'a>,
    key: Option<CopyKey>,
}

pub(super) struct Batch<'a> {
    client: &'a Client,
    target: Target<'a>,
    items: Vec<Item<'a>>,
    mode: WriteMode,
}

impl<'a> Batch<'a> {
    pub(super) fn try_new(batch: &[Transfer<'a>], mode: WriteMode) -> Result<Self> {
        let mut items = Vec::with_capacity(batch.len());
        let mut destination = None;
        let mut keys = HashSet::new();
        for &entry in batch {
            let (source, remote) = match entry {
                Transfer::Upload(path, remote) => (Source::File(path), remote),
                Transfer::Relay(from, remote) => (Source::Relay(from), remote),
                Transfer::Bytes(name, bytes, client) => {
                    (Source::Bytes(name, bytes), RemoteTarget::Private(client))
                }
                Transfer::Download(..) => return Err(Error::BatchDestination),
            };
            let (target, key) = match remote {
                RemoteTarget::Private(_) => (Target::Private, None),
                RemoteTarget::PrivateCopy(_, key) => {
                    if !keys.insert(key) {
                        return Err(Error::Duplicate);
                    }
                    (Target::Keyed, Some(key))
                }
                RemoteTarget::Named { path, layout, .. } => (Target::Named { path, layout }, None),
            };
            let client = remote.client();
            let (first, kind): (&Client, _) = *destination.get_or_insert((client, target));
            if !ptr::eq(first, client) || kind != target {
                return Err(Error::BatchDestination);
            }
            items.push(Item { source, key });
        }
        let (client, target) = destination.ok_or(Error::BatchSize)?;
        if batch.len() > 1
            && matches!(
                target,
                Target::Named {
                    layout: CopyLayout::Exact | CopyLayout::Automatic,
                    ..
                }
            )
        {
            return Err(Error::BatchDestination);
        }
        Ok(Self {
            client,
            target,
            items,
            mode,
        })
    }

    pub(super) async fn copy(
        self,
        recursive: bool,
        attributes: CopyAttributes,
        events: &mut Events<'_, impl FnMut(CopyEvent<'_>)>,
        canceled: impl Future<Output = ()>,
    ) -> Result<Vec<PathBuf>> {
        let count = self.items.len();
        let kind = match self.target {
            Target::Private => UploadKind::Private,
            Target::Keyed => UploadKind::Keyed {
                mode: self.mode,
                attributes,
            },
            Target::Named { .. } => UploadKind::Named(attributes),
        };
        let attributes = match kind {
            UploadKind::Private => None,
            UploadKind::Named(attributes) | UploadKind::Keyed { attributes, .. } => {
                Some(attributes)
            }
        };
        let mut header = UploadBatchHeader { items: count, kind }.encode()?.to_vec();
        if let Target::Named { path, layout } = self.target {
            header.extend(
                NamedUpload {
                    path,
                    layout,
                    mode: self.mode,
                }
                .prefix()?,
            );
        }
        tokio::pin!(canceled);
        check_batch(&self.items, "Upload", events, canceled.as_mut(), |item| {
            item.source.check(recursive, attributes)
        })
        .await?;

        let mut items = self.items.into_iter();
        let Item { source, key } = items.next().ok_or(Error::BatchSize)?;
        let first = Box::pin(stage("Upload", canceled.as_mut(), async {
            events.start(0);
            source.open(recursive, attributes).await
        }))
        .await?;
        let (_, mut send, mut recv) = Box::pin(stage(
            "Upload",
            canceled.as_mut(),
            self.client.file_service(FileService::Upload),
        ))
        .await?;

        let transmit = async {
            let mut budget = CopyBudget::default();
            if let Err(error) = write(&mut send, &header).await {
                return Err(rejected_or(status(&mut recv), error).await);
            }
            first
                .send(key, &mut send, &mut recv, &mut budget, events.progress(0))
                .await?;
            for (index, item) in (1..).zip(items) {
                events.start(index);
                item.source
                    .open(recursive, attributes)
                    .await?
                    .send(
                        item.key,
                        &mut send,
                        &mut recv,
                        &mut budget,
                        events.progress(index),
                    )
                    .await?;
            }
            Ok(())
        };
        if let Err(error) = Box::pin(stage("Upload", canceled.as_mut(), transmit)).await {
            abort_transfer(&mut send);
            return Err(error);
        }

        finish_upload(&mut send, &mut recv, count, canceled).await
    }
}

async fn finish_upload(
    send: &mut SendStream,
    recv: &mut RecvStream,
    count: usize,
    canceled: impl Future<Output = ()>,
) -> Result<Vec<PathBuf>> {
    let finish = send.finish();
    let timeout = if finish.is_ok() {
        PREPARE_TIMEOUT
    } else {
        IDLE_TIMEOUT
    };
    let result = tokio::select! {
        biased;
        result = receipt(recv, count, timeout) => result,
        () = canceled => return Err(Error::UploadUnconfirmed(Box::new(Error::Canceled("Upload")))),
    };
    match result {
        Ok(paths) => Ok(paths),
        Err(error @ (Error::UploadCommit(_) | Error::UploadRejected(_))) => Err(error),
        Err(error) => Err(Error::UploadUnconfirmed(Box::new(
            finish.err().map_or(error, Error::from),
        ))),
    }
}

async fn send_phase(
    recv: &mut RecvStream,
    timeout: Duration,
    transmit: impl Future<Output = Result<()>>,
) -> Result<()> {
    let response = status(recv);
    tokio::pin!(transmit, response);
    let sent = tokio::select! {
        biased;
        result = &mut transmit => result,
        result = &mut response => {
            result?;
            return transmit.await;
        }
    };

    match sent {
        Ok(()) => time::timeout(timeout, response)
            .await
            .map_err(|error| Error::Timeout("Timed out waiting for the upload response", error))?,
        Err(error) => Err(rejected_or(response, error).await),
    }
}

async fn rejected_or(response: impl Future<Output = Result<()>>, error: Error) -> Error {
    if matches!(error, Error::Transport(StreamError::Write(_)))
        && let Ok(Err(rejection @ (Error::Rejected(_) | Error::UploadCommit(_)))) =
            time::timeout(IDLE_TIMEOUT, response).await
    {
        return rejection;
    }
    error
}

async fn receipt(recv: &mut RecvStream, count: usize, timeout: Duration) -> Result<Vec<PathBuf>> {
    let reply = time::timeout(timeout, reply(recv))
        .await
        .map_err(|error| Error::Timeout("Timed out waiting for the upload receipt", error))??;
    match reply {
        Reply::Accepted => (),
        Reply::Rejected(reason) => return Err(Error::UploadRejected(reason)),
        Reply::PublicationFailed(failure) => return Err(Error::UploadCommit(failure)),
    }
    let mut paths = Vec::with_capacity(count);
    for _ in 0..count {
        let mut length = [0; 2];
        time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut length)).await??;
        let length = usize::from(u16::from_be_bytes(length));
        if !(1..MAX_RECEIPT).contains(&length) {
            return Err(Error::UploadReceipt);
        }
        let mut path = vec![0; length];
        time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut path)).await??;
        let path = str::from_utf8(&path)?;
        copy_path(path).map_err(|_| Error::UploadReceipt)?;
        paths.push(PathBuf::from(path));
    }
    time::timeout(IDLE_TIMEOUT, recv.expect_end()).await??;
    Ok(paths)
}

async fn write(send: &mut SendStream, bytes: &[u8]) -> Result<()> {
    Ok(time::timeout(IDLE_TIMEOUT, send.write_all(bytes)).await??)
}

async fn status(recv: &mut RecvStream) -> Result<()> {
    match reply(recv).await? {
        Reply::Accepted => Ok(()),
        Reply::Rejected(reason) => Err(Error::Rejected(reason)),
        Reply::PublicationFailed(failure) => Err(Error::UploadCommit(failure)),
    }
}

enum Reply {
    Accepted,
    Rejected(String),
    PublicationFailed(UploadFailure),
}

async fn reply(recv: &mut RecvStream) -> Result<Reply> {
    let mut status = [0];
    recv.read_exact(&mut status).await?;
    match status[0] {
        0 => Ok(Reply::Accepted),
        1 => {
            let message = time::timeout(IDLE_TIMEOUT, recv.read_bounded(MAX_RECEIPT)).await??;
            Ok(Reply::Rejected(
                String::from_utf8_lossy(&message).into_owned(),
            ))
        }
        UPLOAD_FAILURE_REPLY => {
            let bytes =
                time::timeout(IDLE_TIMEOUT, recv.read_bounded(MAX_PUBLICATION_REPLY)).await??;
            Ok(Reply::PublicationFailed(UploadFailure::decode(&bytes)?))
        }
        _ => Err(Error::UploadReceipt),
    }
}
