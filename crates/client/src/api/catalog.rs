//! Read complete catalog snapshots from a workspace stream.

use crate::{Error, Result, Stream};
use kade_protocol::api::catalog::{CatalogDecoder, WorkspaceSnapshot};
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::frame;
use std::io::{Read, Write};

/// A subscription to pane metadata and ordered tabs from a single host.
pub struct Catalog<R> {
    reader: R,
    decoder: CatalogDecoder,
}

impl<R: Read> Catalog<R> {
    /// Subscribe to complete workspace updates. Keep the reader for subsequent snapshots.
    ///
    /// # Errors
    /// Return an error if the subscription frame cannot be written.
    pub fn open(reader: R, writer: &mut dyn Write) -> Result<Self> {
        Ok(Self {
            reader,
            decoder: CatalogDecoder::subscribe(writer)?,
        })
    }

    /// Wait for the next complete snapshot, skipping heartbeats.
    ///
    /// # Errors
    /// Reject stream errors, malformed updates, a different protocol or an unexpected change in
    /// revision order.
    pub fn snapshot(&mut self) -> Result<WorkspaceSnapshot> {
        self.snapshot_until(|| false)
    }

    /// Wait for an update. Check for cancellation between individual frames so
    /// heartbeats on an idle host cannot keep a closed subscriber alive.
    ///
    /// # Errors
    /// Return cancellation or the same errors as [`Self::snapshot`].
    pub fn snapshot_until(&mut self, canceled: impl Fn() -> bool) -> Result<WorkspaceSnapshot> {
        loop {
            if canceled() {
                return Err(Error::Canceled("Catalog subscription"));
            }
            let (kind, data) = frame::read_frame(&mut self.reader)?;
            if let Some(snapshot) = self.decoder.receive(kind, &data)? {
                return Ok(snapshot);
            }
        }
    }
}

/// A live subscription. Keep both halves of the connection for the lifetime of the feed.
pub struct Subscription {
    /// First complete update, including the host identity for this connection.
    pub first: WorkspaceSnapshot,
    /// Further snapshots in revision order.
    pub updates: Catalog<Box<dyn Read + Send>>,
    _writer: Box<dyn Write + Send>,
}

impl Subscription {
    /// Send the subscription with service admission and wait for the first complete update.
    ///
    /// # Errors
    /// Reject cancellation, transport failures, invalid catalogs and host errors.
    pub fn open(
        policy: ProtocolPolicy,
        canceled: impl Fn() -> bool,
        connect: impl FnOnce(&[u8]) -> Result<Stream>,
    ) -> Result<Self> {
        if canceled() {
            return Err(Error::Canceled("Catalog subscription"));
        }
        let mut request = Vec::new();
        let decoder = CatalogDecoder::subscribe_with(&mut request, policy)?;
        let Stream {
            read: reader,
            write: writer,
        } = connect(&request)?;
        let mut updates = Catalog { reader, decoder };
        Ok(Self {
            first: updates.snapshot_until(canceled)?,
            updates,
            _writer: writer,
        })
    }
}

#[cfg(test)]
mod tests;
