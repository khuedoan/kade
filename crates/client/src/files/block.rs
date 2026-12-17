//! Bridge framed reads to the same bounded, staged sink used for machine downloads.

use super::{Error, Result};
use crate::api::Reply;
use crate::host::Host;
use kade_protocol::BlockId;
use kade_protocol::api::block::service::FilesystemStat;
use kade_protocol::api::block::{BlockMethod, BlockStream};
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::filesystem::{CopyBudget, TransferLimit};
use tokio::fs::File;
use tokio::io::AsyncWriteExt as _;
use tokio::task;

pub(super) async fn check(host: &Host, block: BlockId, source: &str) -> Result<u64> {
    let host = host.clone();
    let path = source.to_owned();
    task::spawn_blocking(move || {
        let command = ApiRequest::Block(BlockRequest::Method {
            block,
            request: BlockMethod::Stat { path },
        });
        let stat = host
            .workspace_request(&command)?
            .one::<FilesystemStat>(b'm')?;
        if !stat.file {
            return Err(Error::File);
        }
        TransferLimit::File.validate(stat.size)?;
        Ok(stat.size)
    })
    .await?
}

pub(super) async fn receive(
    host: &Host,
    block: BlockId,
    source: &str,
    output: &mut File,
    budget: &mut CopyBudget,
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    let host = host.clone();
    let path = source.to_owned();
    let (send, chunks) = async_channel::bounded(1);
    let mut remaining = *budget;
    let worker = task::spawn_blocking(move || {
        let command = ApiRequest::Block(BlockRequest::Stream {
            block,
            request: BlockStream::Read { path },
        });
        let mut reply = host.workspace_request(&command)?;
        let size = reply.row::<u64>(b'm')?.ok_or(Error::DownloadResponse)?;
        TransferLimit::File.validate(size)?;
        remaining.reserve(size)?;
        let mut received = 0;
        loop {
            match reply.read_next()? {
                Reply::Output(bytes)
                    if !bytes.is_empty() && bytes.len() as u64 <= size - received =>
                {
                    received += bytes.len() as u64;
                    send.send_blocking((bytes, received, size))
                        .map_err(|_| Error::Canceled("Download"))?;
                }
                Reply::Finished(None) if received == size => return Ok((size, remaining)),
                _ => return Err(Error::DownloadResponse),
            }
        }
    });
    while let Ok((bytes, done, size)) = chunks.recv().await {
        output.write_all(&bytes).await?;
        progress(done, size);
    }
    let (size, remaining) = worker.await??;
    *budget = remaining;
    if size == 0 {
        progress(0, 0);
    }
    Ok(())
}
