//! Read a single workspace snapshot and release the subscription.

use super::{Client, TERMINAL_SERVICE, open_service};
use crate::{Error, Result};
use kade_protocol::api::catalog::{CatalogDecoder, WorkspaceSnapshot};
use kade_protocol::frame;
use std::time::Duration;
use tokio::time;

impl Client {
    /// Read one workspace catalog from this authenticated publisher.
    async fn workspace_snapshot_async(&self) -> Result<WorkspaceSnapshot> {
        time::timeout(Duration::from_secs(6), async {
            let active = self.active_connection().await?;
            let mut request = vec![TERMINAL_SERVICE];
            let mut decoder = CatalogDecoder::subscribe(&mut request)?;
            let (_send, mut recv) = open_service(&active.link, &request).await?;

            loop {
                let mut header = [0; frame::HEADER_LEN];
                recv.read_exact(&mut header).await?;
                let (operation, size) = frame::decode_header(header)?;
                let mut data = vec![0; size];
                recv.read_exact(&mut data).await?;

                if let Some(snapshot) = decoder.receive(operation, &data)? {
                    active.workspace.observe_catalog(&snapshot.catalog);
                    return Ok(snapshot);
                }
            }
        })
        .await
        .map_err(|source| Error::Timeout("The host did not return its workspace", source))?
    }

    /// Return the first complete catalog. Drop the subscription on cancellation.
    ///
    /// # Errors
    ///
    /// Fails on cancellation, timeout, connection failure or an invalid catalog.
    pub fn workspace_snapshot(
        &self,
        canceled: impl Future<Output = ()>,
    ) -> Result<WorkspaceSnapshot> {
        self.until_canceled(canceled, self.workspace_snapshot_async())
    }
}
