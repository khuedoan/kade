//! Transfer an exact byte count. A reset cancels a partial upload.

mod worker;

use super::{Error, RecvStream, Result, SendStream};
use kade_paths::transfer::merge::{Stage, Staged};
use kade_paths::transfer::{
    ArchivePolicy, ArchiveSize, LinkPolicy, MetadataPolicy, Source, SourceLimits,
};
use kade_protocol::filesystem::{CopyAttributes, CopyLinks, CopyPermissions, TransferLimit};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, ErrorKind};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs::File as AsyncFile;
use tokio::io::{self as aio, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::{task, time};
use tokio_util::io::SyncIoBridge;
pub use worker::CopyTask;

/// Limits for both ends of a file transfer.
pub const SOURCE_LIMITS: SourceLimits = SourceLimits {
    file: TransferLimit::File.bytes(),
    tree: TransferLimit::Tree.bytes(),
};

const fn metadata_policy(permissions: CopyPermissions) -> MetadataPolicy {
    match permissions {
        CopyPermissions::Private => MetadataPolicy::PrivateMode,
        CopyPermissions::PreserveMode => MetadataPolicy::PreserveMode,
    }
}

/// Apply the requested permissions and link policy to a copied tree.
#[must_use]
pub const fn archive_policy(attributes: CopyAttributes) -> ArchivePolicy {
    let links = match attributes.links {
        CopyLinks::Internal => LinkPolicy::Internal,
        CopyLinks::AllowExternal => LinkPolicy::AllowExternal,
    };
    ArchivePolicy::Copy(metadata_policy(attributes.permissions), links)
}

const CHUNK_BYTES: usize = 64 * 1024;
pub(super) const DOWNLOAD_SOURCE_FAILED: u32 = 3;

/// Time allowed for one read or write during a file transfer.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Time to check a source, prepare an item or confirm its publication.
pub const PREPARE_TIMEOUT: Duration = Duration::from_mins(15);

/// Cancel a partial transfer without sending a successful end of stream.
pub fn abort_transfer(send: &mut SendStream) {
    send.reset(1);
}

/// Read one transfer from another host. Keep one extra byte so the sender can reject excess data.
#[must_use]
pub fn relay_source(recv: RecvStream, size: u64) -> impl AsyncRead + Unpin {
    recv.0.take(size.saturating_add(1))
}

/// Finish a download or signal that the host could not read the admitted source.
///
/// # Errors
/// Returns the source or transport failure that stopped the download.
pub async fn send_download(source: Source, mut send: SendStream) -> Result<()> {
    let Err(error) = write_source(source, &mut send, |_, _| {}).await else {
        return send.finish();
    };

    match error {
        Error::Io(_) | Error::SourceChanged => {
            tracing::warn!(%error, "Cannot read the download source");
            send.reset(DOWNLOAD_SOURCE_FAILED);
        }
        _ => abort_transfer(&mut send),
    }
    Err(error)
}

/// Send a measured source without materializing a directory archive on disk.
/// The caller finishes the stream or resets it on failure.
///
/// # Errors
/// Fails on a changed source, a file-system error, an idle timeout or a closed stream.
pub async fn write_source(
    source: Source,
    send: &mut SendStream,
    progress: impl FnMut(u64, u64),
) -> Result<()> {
    let size = source.size();
    let folder = match source {
        Source::File(file) => {
            let (file, limit) = file.into_reader();
            let reader = AsyncFile::from_std(file).take(limit);
            return write_contents(reader, size, send, progress).await;
        }
        Source::Directory(folder) => folder,
    };

    let (reader, writer) = aio::duplex(CHUNK_BYTES);
    let pack = CopyTask::spawn(move |canceled| {
        let writer = BufWriter::with_capacity(CHUNK_BYTES, SyncIoBridge::new(writer));
        folder.write_to(writer, canceled)
    });

    let transmitted = write_contents(reader, size, send, progress).await;
    pack.cancel();
    let packed = pack
        .await
        .map_err(io::Error::other)
        .and_then(|result| result);
    if let Err(error) = packed
        && matches!(transmitted, Ok(()) | Err(Error::SourceChanged))
    {
        return Err(error.into());
    }
    transmitted
}

/// Write exactly the advertised bytes. The sender finishes the stream to commit
/// or resets it to discard the pending transfer.
///
/// # Errors
/// Fails if the source size changes, reading fails or the peer stops receiving data.
pub async fn write_contents(
    mut reader: impl AsyncRead + Unpin,
    size: u64,
    send: &mut SendStream,
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    let mut chunk = vec![0; CHUNK_BYTES];
    let mut transferred = 0;

    while transferred < size {
        let limit = chunk
            .len()
            .min(usize::try_from(size - transferred).unwrap_or(usize::MAX));
        let count = time::timeout(IDLE_TIMEOUT, reader.read(&mut chunk[..limit])).await??;
        if count == 0 {
            return Err(Error::SourceChanged);
        }

        time::timeout(IDLE_TIMEOUT, send.write_all(&chunk[..count])).await??;
        transferred += count as u64;
        progress(transferred, size);
    }

    if time::timeout(IDLE_TIMEOUT, reader.read(&mut [0])).await?? != 0 {
        return Err(Error::SourceChanged);
    }
    if size == 0 {
        progress(0, 0);
    }
    Ok(())
}

/// Copy a bounded stream to its destination.
///
/// # Errors
/// Fails on an idle timeout, a size mismatch or an I/O error.
pub async fn receive_contents(
    recv: &mut RecvStream,
    size: u64,
    writer: &mut (impl AsyncWrite + Unpin),
    progress: impl FnMut(u64, u64),
) -> Result<()> {
    receive_item(recv, size, writer, progress).await?;
    finish_download(recv).await
}

/// Require the end of a single download after its advertised payload.
///
/// # Errors
/// Fails if the sender does not finish the stream or sends excess bytes.
pub async fn finish_download(recv: &mut RecvStream) -> Result<()> {
    match time::timeout(IDLE_TIMEOUT, recv.0.read_chunk(1)).await?? {
        Some(_) => Err(Error::TooLong),
        None => Ok(()),
    }
}

/// Unpack a bounded archive directly into a private stage. The next item, if
/// present, remains in the stream for the batch decoder. Returns `None` on cancellation.
///
/// # Errors
/// Fails on an invalid archive, an I/O error, a timeout or an incomplete item.
pub async fn receive_folder(
    recv: &mut RecvStream,
    stage: Arc<Stage>,
    size: ArchiveSize,
    policy: ArchivePolicy,
    progress: impl FnMut(u64, u64),
    stop: impl Future,
) -> Result<Option<Staged>> {
    let (reader, mut writer) = aio::duplex(CHUNK_BYTES);
    let mut extract = CopyTask::spawn(move |canceled| {
        let reader = BufReader::with_capacity(CHUNK_BYTES, SyncIoBridge::new(reader));
        stage.extract(reader, size, policy, canceled)
    });

    let receive = async {
        let received = receive_item(recv, size.bytes(), &mut writer, progress).await;
        drop(writer);
        received?;
        Ok::<_, Error>((&mut extract).await)
    };
    let failure = tokio::select! {
        biased;
        _ = stop => {
            recv.stop(1);
            None
        }
        result = receive => match result {
            Ok(staged) => return Ok(Some(staged.map_err(io::Error::other)??)),
            Err(error) => Some(error),
        }
    };

    extract.cancel();
    let cleanup = time::timeout(IDLE_TIMEOUT, extract).await;
    match (failure, cleanup) {
        (Some(Error::Io(pipe)), Ok(Ok(Err(cause)))) if pipe.kind() == ErrorKind::BrokenPipe => {
            Err(cause.into())
        }
        (Some(error), _) => Err(error),
        (None, _) => Ok(None),
    }
}

/// Read exactly one item, leaving any following fields in the stream.
///
/// # Errors
/// Fails on an idle timeout, a truncated item or an I/O error.
pub async fn receive_item(
    recv: &mut RecvStream,
    size: u64,
    writer: &mut (impl AsyncWrite + Unpin),
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    // A chunk is often one packet. Each file write crosses to a blocking thread.
    let mut writer = aio::BufWriter::with_capacity(CHUNK_BYTES, writer);
    let mut received = 0;

    while received < size {
        let limit = CHUNK_BYTES.min(usize::try_from(size - received).unwrap_or(usize::MAX));
        let Some(chunk) = time::timeout(IDLE_TIMEOUT, recv.0.read_chunk(limit)).await?? else {
            return Err(Error::Incomplete);
        };
        writer.write_all(&chunk).await?;
        received += chunk.len() as u64;
        progress(received, size);
    }
    writer.flush().await?;
    if size == 0 {
        progress(0, 0);
    }
    Ok(())
}

/// Recover exclusive ownership of a staging file after transfer or cancellation.
///
/// # Errors
/// Returns a write error from the pending filesystem operation.
pub async fn finish_file(mut file: AsyncFile) -> io::Result<File> {
    let flushed = file.flush().await;
    let file = exclusive_file(file).await;
    flushed.map(|()| file)
}

async fn exclusive_file(mut file: AsyncFile) -> File {
    loop {
        match file.try_into_std() {
            Ok(file) => return file,
            Err(pending) => file = pending,
        }
        task::yield_now().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future;
    use tokio::runtime::Builder;
    use tokio::sync::oneshot;

    #[test]
    fn a_canceled_file_operation_releases_its_handle_before_publication() -> anyhow::Result<()> {
        let runtime = Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()?;
        runtime.block_on(async {
            let mut file = AsyncFile::from_std(tempfile::tempfile()?);
            file.write_all(b"checked").await?;
            file.flush().await?;

            let (release, held) = oneshot::channel::<()>();
            let blocker = task::spawn_blocking(move || held.blocking_recv());
            tokio::select! {
                biased;
                result = file.metadata() => panic!("metadata should be waiting for the worker: {result:?}"),
                () = future::ready(()) => (),
            }

            let finished = finish_file(file);
            tokio::pin!(finished);
            tokio::select! {
                biased;
                result = &mut finished => panic!("the worker still owns the file: {result:?}"),
                () = future::ready(()) => (),
            }
            release.send(()).unwrap();
            blocker.await??;
            assert_eq!(finished.await?.metadata()?.len(), 7);
            Ok(())
        })
    }
}
