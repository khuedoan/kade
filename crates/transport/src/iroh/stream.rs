//! Bound reads, acknowledge delivery and bridge async streams to blocking clients.

use super::{Result, Route};
use iroh::endpoint;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::time;
use tokio_util::sync::CancellationToken;

/// A sending half with explicit completion and peer acknowledgement.
#[derive(Debug)]
pub struct SendStream(pub(super) endpoint::SendStream);

impl SendStream {
    pub(super) fn reset(&mut self, code: u32) {
        match self.0.reset(code.into()) {
            Ok(()) | Err(endpoint::ClosedStream { .. }) => {}
        }
    }

    /// Write one complete field.
    ///
    /// # Errors
    /// Fails if the peer stops reading or the connection ends.
    pub async fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        Ok(self.0.write_all(bytes).await?)
    }

    /// Signal the end of this message without closing the receiving half.
    ///
    /// # Errors
    /// Fails if the stream is already closed.
    pub fn finish(&mut self) -> Result<()> {
        Ok(self.0.finish()?)
    }

    /// Wait for receipt of all sent bytes. A peer cancellation returns false.
    ///
    /// # Errors
    /// Fails if the connection ends before the result arrives.
    pub fn acknowledged(&self) -> impl Future<Output = Result<bool>> + use<> {
        let stopped = self.0.stopped();
        async move { Ok(stopped.await?.is_none()) }
    }
}

/// A receiving half. Callers must bound every read.
#[derive(Debug)]
pub struct RecvStream(pub(super) endpoint::RecvStream);

impl RecvStream {
    pub(super) fn stop(&mut self, code: u32) {
        match self.0.stop(code.into()) {
            Ok(()) | Err(endpoint::ClosedStream { .. }) => {}
        }
    }

    /// Fill a fixed-size field.
    ///
    /// # Errors
    /// Fails on a short read or transport failure.
    pub async fn read_exact(&mut self, bytes: &mut [u8]) -> Result<()> {
        Ok(self.0.read_exact(bytes).await?)
    }

    /// Read a variable-length field terminated by end of stream.
    ///
    /// # Errors
    /// Rejects excess bytes and interrupted messages.
    pub async fn read_bounded(&mut self, limit: usize) -> Result<Vec<u8>> {
        Ok(self.0.read_to_end(limit).await?)
    }

    /// Require a clean end of stream.
    ///
    /// # Errors
    /// Rejects trailing bytes and interrupted messages.
    pub async fn expect_end(&mut self) -> Result<()> {
        self.read_bounded(0).await.map(drop)
    }
}

/// When a blocked read gives up.
pub enum ReadLimit {
    /// Allow each read this long.
    Idle(Duration),
    /// Stop all reads at one instant.
    Until(time::Instant),
}

/// The receiving half. Cancel its token to wake a blocked read.
pub struct Reader {
    canceled: CancellationToken,
    stream: endpoint::RecvStream,
    route: Arc<Route>,
    /// Applies from the next read. `None` waits for the peer.
    pub limit: Option<ReadLimit>,
}

impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        use tokio::io::AsyncReadExt;

        self.route.device().runtime().block_on(async {
            let read = async {
                tokio::select! {
                    biased;
                    () = self.canceled.cancelled() => Err(io::ErrorKind::ConnectionAborted.into()),
                    result = AsyncReadExt::read(&mut self.stream, bytes) => result,
                }
            };

            match self.limit {
                Some(ReadLimit::Idle(period)) => time::timeout(period, read).await,
                Some(ReadLimit::Until(until)) => time::timeout_at(until, read).await,
                None => return read.await,
            }
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
        })
    }
}

/// The sending half keeps the device running after the client or reader closes.
pub struct Writer {
    stream: endpoint::SendStream,
    canceled: CancellationToken,
    route: Arc<Route>,
}

impl Writer {
    /// Wake a paired reader when a write failed.
    pub fn cancel_read(&self) {
        self.canceled.cancel();
    }
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.route
            .device()
            .runtime()
            .block_on(AsyncWriteExt::write(&mut self.stream, bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.route.device().runtime().block_on(self.stream.flush())
    }
}

impl Route {
    /// Hold this route and its runtime until both halves close.
    #[must_use]
    pub fn blocking(
        self: &Arc<Self>,
        send: SendStream,
        recv: RecvStream,
        limit: Option<ReadLimit>,
    ) -> (Reader, Writer) {
        let canceled = CancellationToken::new();
        let reader = Reader {
            canceled: canceled.clone(),
            stream: recv.0,
            route: Arc::clone(self),
            limit,
        };
        let writer = Writer {
            stream: send.0,
            canceled,
            route: Arc::clone(self),
        };
        (reader, writer)
    }
}
