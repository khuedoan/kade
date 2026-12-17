//! Receive a full upload batch before publishing through checked directory handles.

use super::{Error, Upload, read_upload, send_error};
use kade_paths::transfer::merge::{self, BatchCommit, Stage, Staged, TreeBudget};
use kade_paths::transfer::{ArchiveSize, Contents};
use kade_protocol::filesystem::{CopyBudget, MAX_RECEIPT, TransferLimit, UploadFailure};
use kade_transport::iroh::transfer::{
    CopyTask, IDLE_TIMEOUT, abort_transfer, finish_file, receive_folder, receive_item,
};
use kade_transport::iroh::{EndpointId, Error as StreamError, RecvStream, SecretKey, SendStream};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use tokio::fs::File;
use tokio::time;

mod advice;
mod grants;
mod staging;
mod target;
mod unix;

pub use advice::UploadGrantSource;
pub(in crate::publisher) use grants::Lifetime;
pub use grants::{WriteGrant, WriteGrantKind, WriteGrants};
use staging::Staging;
pub(in crate::publisher) use staging::recover;
use target::{Destination, Target};
pub(super) use unix::receipt;

const STAGE_PREFIX: &str = ".kade-copy-";

struct Received {
    target: Target,
    staged: Staged,
}

struct Batch {
    destination: Destination,
    pending: Vec<Received>,
}

impl Batch {
    async fn receive(
        grants: &WriteGrants,
        workspace: &Path,
        peer: EndpointId,
        identity: &SecretKey,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> Result<Self, Error> {
        let (destination, count) = tokio::select! {
            biased;
            _ = send.acknowledged() => return Err(Error::Canceled),
            result = Destination::read(grants, workspace, peer, recv) => result?,
        };
        destination.check()?;

        let staging = Staging::for_upload(&destination, workspace, identity).await?;
        destination.check()?;

        let names = staging.allocate().await?;
        let payloads = staging.payloads(count).await?;
        let mut pending = Vec::with_capacity(count);
        let mut budget = CopyBudget::default();
        let mut trees = TreeBudget::default();
        for index in 0..count {
            let stage = payloads.item(index).await?;
            let (target, upload) = tokio::select! {
                biased;
                _ = send.acknowledged() => return Err(Error::Canceled),
                result = destination.item(&stage, recv) => result?,
            };
            budget.reserve(upload.size)?;
            merge::check_space(destination.handle(), upload.size)?;
            names.reserve(target.reserved_name()).map_err(|error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    Error::Duplicate
                } else {
                    error.into()
                }
            })?;
            let staged = receive_item_into(stage, &upload, send, recv).await?;
            trees.reserve(&staged)?;
            send.write_all(&[0]).await?;
            pending.push(Received { target, staged });
        }
        tokio::select! {
            biased;
            _ = send.acknowledged() => return Err(Error::Canceled),
            result = time::timeout(IDLE_TIMEOUT, recv.expect_end()) => result??,
        }
        Ok(Self {
            destination,
            pending,
        })
    }

    fn publish(self, canceled: impl Fn() -> bool) -> Result<Vec<String>, Error> {
        let mut checked = Vec::with_capacity(self.pending.len());
        let root = self.destination.handle();
        self.destination.check()?;
        for Received { target, staged } in self.pending {
            if canceled() {
                return Err(Error::Canceled);
            }
            let prepared =
                target
                    .prepare(root, staged, &canceled)
                    .map_err(|source| Error::Publish {
                        path: Path::new(&target.name).to_owned(),
                        source: Box::new(source),
                    })?;
            checked.push((target.name, target.receipt, prepared));
        }

        self.destination.check()?;
        if canceled() {
            return Err(Error::Canceled);
        }
        let mut paths = Vec::with_capacity(checked.len());
        let mut batch = BatchCommit::default();
        for (name, receipt, ready) in checked {
            self.destination
                .check()
                .and_then(|()| ready.check(root))
                .map_err(|source| Error::Commit {
                    path: Path::new(&name).to_owned(),
                    published: batch.published(),
                    source: Box::new(source),
                })?;
            batch.publish(ready.prepared).map_err(|error| {
                let (published, entry, cause) = error.into_parts();
                let mut path = Path::new(&name).to_owned();
                path.extend(entry.components());
                Error::Commit {
                    path,
                    published,
                    source: Box::new(target::publish_error(cause)),
                }
            })?;
            paths.push(receipt);
        }
        Ok(paths)
    }
}

pub(in crate::publisher) async fn receive(
    grants: &WriteGrants,
    source: UploadGrantSource,
    workspace: &Path,
    peer: EndpointId,
    identity: &SecretKey,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<(), StreamError> {
    send.write_all(&[0]).await?;
    let result = receive_batch(grants, workspace, peer, identity, &mut send, &mut recv).await;
    match result {
        Ok(paths) => time::timeout(IDLE_TIMEOUT, async {
            send.write_all(&[0]).await?;
            for path in paths {
                let length = u16::try_from(path.len()).expect("bounded receipt");
                send.write_all(&length.to_be_bytes()).await?;
                send.write_all(path.as_bytes()).await?;
            }
            send.finish()
        })
        .await
        .unwrap_or_else(|_| {
            abort_transfer(&mut send);
            Ok(())
        }),
        Err(Error::Canceled) => Ok(()),
        Err(Error::Stream(error)) if error.canceled() => Ok(()),
        Err(error) => {
            if let Error::Commit {
                path,
                published,
                source: cause,
            } = &error
            {
                let path = path.to_string_lossy();
                let reason = source.message(cause);
                let count = published.get();
                let reply = UploadFailure::encode(count, &path, &reason).or_else(|error| {
                    let (name, entry) = path.split_once('/').ok_or(error)?;
                    let reason = format!("{reason}. Folder entry {entry:?}");
                    let end = reason.floor_char_boundary(MAX_RECEIPT);
                    UploadFailure::encode(count, name, &reason[..end])
                });
                if let Ok(reply) = reply {
                    send.write_all(&reply).await?;
                    return send.finish();
                }
            }
            send_error(&mut send, source.message(&error)).await
        }
    }
}

async fn receive_batch(
    grants: &WriteGrants,
    workspace: &Path,
    peer: EndpointId,
    identity: &SecretKey,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Result<Vec<String>, Error> {
    let batch = Batch::receive(grants, workspace, peer, identity, send, recv).await?;
    let grants = grants.clone();
    let worker = CopyTask::spawn(move |canceled| {
        let _guard = grants.publish.lock().expect("write grant mutex");
        batch.destination.check_grant(&grants)?;
        batch.publish(canceled)
    });
    tokio::select! {
        biased;
        _ = send.acknowledged() => Err(Error::Canceled),
        result = worker => result?,
    }
}

async fn receive_item_into(
    stage: Arc<Stage>,
    upload: &Upload,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Result<Staged, Error> {
    let attributes = match upload.contents {
        Contents::File(attributes) => attributes,
        Contents::Directory(policy) => {
            let size = ArchiveSize::try_new(upload.size, TransferLimit::Tree.bytes())?;
            send.write_all(&[0]).await?;
            let stop = send.acknowledged();
            return match receive_folder(recv, stage, size, policy, |_, _| {}, stop).await {
                Err(StreamError::Io(error)) => Err(Error::Io(error)),
                result => result?.ok_or(Error::Canceled),
            };
        }
    };
    let mut file = File::from_std(stage.payload()?);
    send.write_all(&[0]).await?;
    let received = tokio::select! {
        biased;
        _ = send.acknowledged() => Err(Error::Canceled),
        result = receive_item(recv, upload.size, &mut file, |_, _| {}) => match result {
            Err(StreamError::Io(error)) => Err(Error::Io(error)),
            result => result.map_err(Error::from),
        },
    };
    let file = finish_file(file).await;
    received?;
    let file = file?;
    let mut finish = CopyTask::spawn(move |canceled| {
        stage.finish_file(file, attributes, TransferLimit::File.bytes(), canceled)
    });
    tokio::select! {
        biased;
        _ = send.acknowledged() => {
            finish.cancel();
            drop(finish.await);
            Err(Error::Canceled)
        }
        result = &mut finish => Ok(result??),
    }
}
