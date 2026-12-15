//! Bound incoming handshakes independently of streams on authenticated connections.

use super::address::{self, InvitationMode};
use super::service::Protocol;
use super::{CloseReason, Connection, EndpointId, Result, SecretKey, identity, listen, listen_for};
use crate::policy::DevicePolicy;
use iroh::endpoint::Incoming;
use iroh::{Endpoint, RelayMode, RelayUrl};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time;

/// Network routes for one publisher. Only the default mode publishes to public discovery.
pub struct Network(RelayMode);

impl Network {
    /// Allow public discovery and the default relays.
    pub const DEFAULT: Self = Self(RelayMode::Default);
    /// Include direct routes in the address and disable all relays.
    pub const DIRECT_ONLY: Self = Self(RelayMode::Disabled);

    /// Use a specific relay without publishing to public discovery.
    ///
    /// # Errors
    /// Rejects an invalid relay URL.
    pub fn via_relay(url: &str) -> Result<Self> {
        Ok(Self(RelayMode::custom([url.parse::<RelayUrl>()?])))
    }
}

/// One publisher's inbound connections and advertised routes.
pub struct Listener {
    endpoint: Endpoint,
    network: Network,
    handshakes: Arc<Semaphore>,
}

impl Listener {
    /// The public identity of the bound publisher.
    #[must_use]
    pub fn public_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    /// The publisher identity used to sign host-issued receipts.
    #[must_use]
    pub fn signing_key(&self) -> &SecretKey {
        self.endpoint.secret_key()
    }

    /// Bind the local device and limit unfinished handshakes.
    ///
    /// # Errors
    /// Fails if the identity cannot be opened or the endpoint cannot bind.
    pub async fn bind(network: Network, port: Option<NonZeroU16>, limit: usize) -> Result<Self> {
        let endpoint = listen(identity::device_key()?, network.0.clone(), port).await?;
        Ok(Self {
            endpoint,
            network,
            handshakes: Arc::new(Semaphore::new(limit)),
        })
    }

    /// Bind a private directory endpoint with no workspace or pairing protocol.
    ///
    /// # Errors
    /// Fails if the identity cannot be opened or the endpoint cannot bind.
    pub async fn bind_directory(port: Option<NonZeroU16>, limit: usize) -> Result<Self> {
        let endpoint = listen_for(
            identity::device_key()?,
            RelayMode::Disabled,
            port,
            &[Protocol::AccountDirectory],
        )
        .await?;
        Ok(Self::from_endpoint(endpoint, limit))
    }

    /// Use an existing endpoint and always share its explicit routes.
    #[must_use]
    pub fn from_endpoint(endpoint: Endpoint, limit: usize) -> Self {
        Self {
            endpoint,
            network: Network::DIRECT_ONLY,
            handshakes: Arc::new(Semaphore::new(limit)),
        }
    }

    /// Prepare an address before starting the lifetime of any invitation.
    ///
    /// # Errors
    /// Fails if the host has no routes or the invitation cannot be created.
    pub async fn advertise<E: From<address::Error>>(
        &self,
        mode: Option<InvitationMode>,
        issue: impl FnOnce(InvitationMode) -> Result<[u8; 32], E>,
    ) -> Result<String, E> {
        let discoverable = matches!(self.network.0, RelayMode::Default);
        if discoverable && mode == Some(InvitationMode::Automatic) {
            return Ok(self.bootstrap(Some(&issue(InvitationMode::Automatic)?))?);
        }
        if !matches!(self.network.0, RelayMode::Disabled)
            && time::timeout(Duration::from_secs(10), self.endpoint.online())
                .await
                .is_err()
        {
            tracing::warn!("Relay unavailable. Using direct addresses");
        }
        let addr = address::advertised(&self.endpoint, discoverable)?;
        Ok(match mode {
            Some(mode) => address::invitation(&addr, &issue(mode)?, mode)?,
            None => address::ticket(&addr)?,
        })
    }

    /// Send temporary direct hints for a discoverable host. Keep private routes explicit.
    ///
    /// # Errors
    /// Fails if the address cannot be encoded.
    pub fn bootstrap(&self, token: Option<&[u8; 32]>) -> Result<String, address::Error> {
        if matches!(self.network.0, RelayMode::Default) {
            return address::bootstrap(&self.endpoint.addr(), token);
        }
        let addr = address::advertised(&self.endpoint, false)?;
        token.map_or_else(
            || address::ticket(&addr),
            |token| address::invitation(&addr, token, InvitationMode::Automatic),
        )
    }

    /// End all connections to the publisher.
    pub async fn close(self) {
        self.endpoint.close().await;
    }

    /// Refuse excess handshakes without delaying existing connections.
    /// Return None when the endpoint closes.
    pub async fn accept(&self) -> Option<Handshake> {
        loop {
            let incoming = self.endpoint.accept().await?;
            if let Ok(permit) = Arc::clone(&self.handshakes).try_acquire_owned() {
                return Some(Handshake {
                    incoming,
                    _permit: permit,
                });
            }
            incoming.refuse();
        }
    }
}

/// A connection attempt. No device identity is available until it succeeds.
pub struct Handshake {
    incoming: Incoming,
    _permit: OwnedSemaphorePermit,
}

impl Handshake {
    /// Establish the peer key and negotiated protocol. The server must still check access.
    pub async fn authenticate(self) -> Option<Connection> {
        let conn = time::timeout(Duration::from_secs(10), self.incoming)
            .await
            .ok()?
            .ok()?;
        let connection: Connection = conn.try_into().ok()?;
        let policy = DevicePolicy::load().ok()?;
        if !policy.permits(connection.protocol().feature()) {
            connection.close(CloseReason::Denied);
            return None;
        }
        Some(connection)
    }
}

#[cfg(test)]
mod tests {
    use super::{InvitationMode, Listener, address, listen};
    use anyhow::Result;
    use iroh::{RelayMode, SecretKey};

    #[tokio::test]
    async fn private_invites_keep_the_route_after_the_grant_is_saved() -> Result<()> {
        let endpoint = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
        let id = endpoint.id();
        let listener = Listener::from_endpoint(endpoint, 1);
        let token = [3; 32];
        let published = listener
            .advertise::<address::Error>(None, |_| unreachable!())
            .await?;
        let invitation = listener
            .advertise::<address::Error>(Some(InvitationMode::Automatic), |_| Ok(token))
            .await?;
        let saved = address::parse_ticket(&published)?;
        assert_eq!(saved.id, id);
        assert!(saved.ip_addrs().next().is_some());
        let expected = address::Target {
            addr: saved,
            token: Some(token),
            hints: vec![],
        };
        for input in [invitation, listener.bootstrap(Some(&token))?] {
            assert_eq!(address::connection(&input)?, expected);
        }
        listener.close().await;
        Ok(())
    }
}
