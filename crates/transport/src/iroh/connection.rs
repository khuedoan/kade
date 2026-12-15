//! A peer identity and protocol come from one completed handshake.

use super::service::Protocol;
use super::{EndpointId, Error, RecvStream, Result, SendStream};
use iroh::endpoint::{self, ConnectionError, Path};

const ACCESS_DENIED: u32 = 1;

/// An established link. The server must still check the device grant.
#[derive(Clone, Debug)]
pub struct Connection {
    link: endpoint::Connection,
    protocol: Protocol,
}

/// Only an explicit refusal requires a new device grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// The peer has not closed the connection.
    Open,
    /// The connection ended without a refusal.
    Disconnected,
    /// The host rejected or revoked this device.
    Denied,
}

/// The reason sent to the peer when ending a connection.
#[derive(Clone, Copy)]
pub enum CloseReason {
    /// End the connection normally.
    Shutdown,
    /// The device does not have a grant.
    Denied,
    /// The device lost its grant during use.
    Revoked,
    /// All host connection slots are in use.
    Busy,
    /// All invitation slots are in use.
    PairingBusy,
    /// The invitation exchange failed.
    PairingFailed,
}

/// The route in use for a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    /// Peer to peer.
    Direct,
    /// Through a relay.
    Relay,
}

impl TryFrom<endpoint::Connection> for Connection {
    type Error = Error;

    fn try_from(link: endpoint::Connection) -> Result<Self> {
        let protocol = Protocol::negotiated(link.alpn()).ok_or(Error::Protocol)?;
        Ok(Self { link, protocol })
    }
}

impl Connection {
    /// The public key authenticated by the transport.
    #[must_use]
    pub fn peer(&self) -> EndpointId {
        self.link.remote_id()
    }

    /// The operation selected in the same handshake.
    #[must_use]
    pub const fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// Check whether the connection can be reused or redialed.
    #[must_use]
    pub fn state(&self) -> ConnectionState {
        match self.link.close_reason() {
            None => ConnectionState::Open,
            Some(ConnectionError::ApplicationClosed(reason))
                if reason.error_code == ACCESS_DENIED.into() =>
            {
                ConnectionState::Denied
            }
            Some(_) => ConnectionState::Disconnected,
        }
    }

    /// End all streams and report the reason to the peer.
    pub fn close(&self, reason: CloseReason) {
        let (code, text): (u32, &[u8]) = match reason {
            CloseReason::Shutdown => (0, b"connection closed"),
            CloseReason::Denied => (ACCESS_DENIED, b"device not allowed"),
            CloseReason::Revoked => (ACCESS_DENIED, b"device revoked"),
            CloseReason::Busy => (2, b"Host busy"),
            CloseReason::PairingBusy => (2, b"Pairing busy"),
            CloseReason::PairingFailed => (3, b"Pairing failed"),
        };
        self.link.close(code.into(), text);
    }

    /// Wait until this authenticated connection ends.
    pub async fn closed(&self) {
        self.link.closed().await;
    }

    /// Open an independent bidirectional stream.
    ///
    /// # Errors
    /// Fails if the connection closes.
    pub async fn open_stream(&self) -> Result<(SendStream, RecvStream)> {
        let (send, recv) = self.link.open_bi().await?;
        Ok((SendStream(send), RecvStream(recv)))
    }

    /// Receive the next stream from the authenticated peer.
    ///
    /// # Errors
    /// Fails if the connection closes.
    pub async fn accept_stream(&self) -> Result<(SendStream, RecvStream)> {
        let (send, recv) = self.link.accept_bi().await?;
        Ok((SendStream(send), RecvStream(recv)))
    }

    /// Bind the owner comparison code to this connection.
    ///
    /// # Errors
    /// Fails if the connection cannot supply the keying material.
    pub fn comparison_code(&self, token: &[u8; 32]) -> Result<String> {
        let mut bytes = [0; 8];
        self.link
            .export_keying_material(&mut bytes, b"EXPORTER-Kade-pairing-v2", token)
            .map_err(|_| Error::PairingCode)?;
        Ok(format!("{:08}", u64::from_be_bytes(bytes) % 100_000_000))
    }

    /// Two handles can refer to different connections to the same device.
    #[must_use]
    pub fn same_link(&self, other: &Self) -> bool {
        self.link.stable_id() == other.link.stable_id()
    }

    /// Report the path currently selected for application data.
    #[must_use]
    pub fn selected_path(&self) -> Option<PathKind> {
        let paths = self.link.paths();
        Self::path_kind(&paths.iter().find(Path::is_selected)?)
    }

    fn path_kind(selected: &Path<'_>) -> Option<PathKind> {
        if selected.is_ip() {
            Some(PathKind::Direct)
        } else if selected.is_relay() {
            Some(PathKind::Relay)
        } else {
            None
        }
    }

    /// Observe the initial selected path and changes in its kind.
    /// An absent path means that the transport has no selection.
    pub async fn watch_selected_path<F: Future<Output = bool>>(
        &self,
        mut report: impl FnMut(Option<PathKind>) -> F,
    ) {
        let mut paths = self.link.paths_stream();
        let mut selected = self.selected_path();
        while report(selected).await {
            selected = if let Some(previous) = selected {
                let Some(next) = paths
                    .wait_none(|path| path.is_selected() && Self::path_kind(path) == Some(previous))
                    .await
                else {
                    break;
                };
                next.iter()
                    .find(Path::is_selected)
                    .as_ref()
                    .and_then(Self::path_kind)
            } else {
                let Some(next) = paths
                    .wait_any(|path| path.is_selected() && Self::path_kind(path).is_some())
                    .await
                else {
                    break;
                };
                Self::path_kind(&next)
            };
        }
    }

    /// Wait for the transport to select a path of the requested kind.
    ///
    /// # Errors
    /// Fails if the connection closes before a matching path is selected.
    pub async fn wait_for_path(&self, kind: PathKind) -> Result<()> {
        self.link
            .paths_stream()
            .wait_any(|path| {
                path.is_selected()
                    && match kind {
                        PathKind::Direct => path.is_ip(),
                        PathKind::Relay => path.is_relay(),
                    }
            })
            .await
            .ok_or(Error::Path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseReason, Connection, PathKind, Protocol};
    use anyhow::{Context as _, Result};
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode};
    use std::future;
    use std::net::Ipv4Addr;
    use std::time::Duration;
    use tokio::sync::oneshot;
    use tokio::time;

    #[tokio::test]
    async fn selected_path_is_reported_and_the_observer_ends_on_close() -> Result<()> {
        let local_endpoint = || {
            Endpoint::builder(presets::Minimal)
                .relay_mode(RelayMode::Disabled)
                .clear_ip_transports()
                .bind_addr((Ipv4Addr::LOCALHOST, 0))
        };
        let host = local_endpoint()?
            .alpns(vec![Protocol::Workspace.alpn().to_vec()])
            .bind()
            .await?;
        let client = local_endpoint()?.bind().await?;

        let (link, incoming) = time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                client.connect(host.addr(), Protocol::Workspace.alpn()),
                async {
                    Ok::<_, anyhow::Error>(host.accept().await.context("fixture stopped")?.await?)
                }
            )
        })
        .await?;
        let link = Connection::try_from(link?)?;
        let incoming = Connection::try_from(incoming?)?;
        let (ready, direct) = oneshot::channel();
        let mut ready = Some(ready);

        time::timeout(Duration::from_secs(5), async {
            let watch = link.watch_selected_path(move |path| {
                if path == Some(PathKind::Direct)
                    && let Some(ready) = ready.take()
                {
                    let _sent = ready.send(());
                }
                future::ready(true)
            });
            let close = async {
                direct.await?;
                incoming.close(CloseReason::Shutdown);
                Ok::<(), oneshot::error::RecvError>(())
            };
            let ((), result) = tokio::join!(watch, close);
            result
        })
        .await??;
        Ok(())
    }
}
