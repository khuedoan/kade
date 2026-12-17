//! The Kade pane protocol over an authenticated Iroh connection.

mod access;
mod blocking;
mod connect;
pub mod hosts;
mod peer;
mod pool;
mod sessions;
mod shared;
mod snapshot;

use crate::api::CommandSession;
use crate::{Error, Result};
pub use access::Access;
pub use connect::{ConnectHost, Connected, Destination};
use kade_protocol::terminal::TERMINAL_SERVICE;
pub use kade_transport::iroh::PathKind;
use kade_transport::iroh::service::{Protocol, open_service, request_service};
use kade_transport::iroh::{
    Connection, ConnectionState, Device, OPEN_TIMEOUT, RecvStream, Route, SendStream, address,
};
pub use peer::PeerId;
pub use pool::ClientPool;
pub use sessions::RemoteSession;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::time;

fn terminal_request(first: &[u8]) -> Vec<u8> {
    [&[TERMINAL_SERVICE], first].concat()
}

struct ActiveConnection {
    link: Connection,
    workspace: CommandSession,
}

impl ActiveConnection {
    fn new(link: Connection) -> Self {
        Self {
            link,
            workspace: CommandSession::default(),
        }
    }
}

/// A connection to one host. The last client or stream releases the relay routes.
pub struct Client {
    id: PeerId,
    route: Arc<Route>,
    hints: Vec<SocketAddr>,
    invitation: Mutex<Option<[u8; 32]>>,
    connection: Mutex<Option<Arc<ActiveConnection>>>,
}

impl Client {
    fn new(target: address::Target, device: Arc<Device>) -> Self {
        Self {
            id: PeerId::new(target.addr.id),
            route: Arc::new(Route::new(device, target.addr)),
            hints: target.hints,
            invitation: Mutex::new(target.token),
            connection: Mutex::new(None),
        }
    }

    /// The authenticated host explicitly denied this device. A network failure
    /// or publisher restart never revokes access.
    #[must_use]
    pub fn access_denied(&self) -> bool {
        self.connection.try_lock().is_ok_and(|slot| {
            slot.as_ref()
                .is_some_and(|active| active.link.state() == ConnectionState::Denied)
        })
    }

    /// Inspect the current data path without dialing or waiting for a connection.
    #[must_use]
    pub fn selected_path(&self) -> Option<PathKind> {
        let active = self.connection.try_lock().ok()?.clone()?;
        if active.link.state() == ConnectionState::Open {
            active.link.selected_path()
        } else {
            None
        }
    }

    /// Observe selected path changes on the current transport without dialing.
    /// Ends when the transport closes or the observer returns false.
    pub async fn watch_selected_path<F: Future<Output = bool>>(
        &self,
        report: impl FnMut(Option<PathKind>) -> F,
    ) {
        let active = self.connection.lock().await.clone();
        if let Some(active) = active {
            active.link.watch_selected_path(report).await;
        }
    }

    /// Open a separate transport for one host. Use [`ClientPool`] to share it.
    ///
    /// # Errors
    /// Returns the same errors as [`ClientPool::client`] on a new pool.
    pub fn try_new(address: &str) -> Result<Self> {
        ClientPool::default().client(address)
    }

    /// The host public key. Route changes do not change this ID.
    #[must_use]
    pub const fn target_id(&self) -> &PeerId {
        &self.id
    }

    /// The device that owns this client's endpoint and worker threads.
    #[must_use]
    pub fn device(&self) -> &Device {
        self.route.device()
    }

    /// Reuse the current authenticated connection or dial a new one.
    ///
    /// # Errors
    /// Returns an error if the connection fails or the device lost access.
    pub async fn connection(&self) -> Result<Connection> {
        Ok(self.active_connection().await?.link.clone())
    }

    async fn active_connection(&self) -> Result<Arc<ActiveConnection>> {
        let mut slot = self.connection.lock().await;
        if let Some(active) = slot.as_ref() {
            match active.link.state() {
                ConnectionState::Open => return Ok(Arc::clone(active)),
                ConnectionState::Denied => return Err(Error::Denied),
                ConnectionState::Disconnected => (),
            }
        }

        let active = Arc::new(ActiveConnection::new(self.connect_peer().await?));
        Ok(Arc::clone(slot.insert(active)))
    }

    pub(crate) async fn connect_peer(&self) -> Result<Connection> {
        let mut invitation = self.invitation.lock().await;
        if let Some(secret) = invitation.as_ref() {
            let peer = self
                .route
                .connect(
                    &self.hints,
                    Protocol::Pair(address::InvitationMode::Automatic),
                )
                .await?;
            let (mut send, mut recv) = peer.open_stream().await?;
            send.write_all(secret).await?;
            send.finish()?;

            let mut result = [0];
            recv.read_exact(&mut result).await?;
            recv.expect_end().await?;
            if result[0] != 0 {
                return Err(Error::Invitation);
            }
            *invitation = None;
            return Ok(peer);
        }

        drop(invitation);
        self.route
            .connect(&self.hints, Protocol::Workspace)
            .await
            .map_err(Into::into)
    }

    fn until_canceled<T>(
        &self,
        canceled: impl Future<Output = ()>,
        request: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        self.device().runtime().block_on(async {
            tokio::select! {
                biased;
                () = canceled => Err(Error::Canceled("Connection")),
                result = request => result,
            }
        })
    }

    /// Open and release a terminal stream to check access before saving a host.
    ///
    /// # Errors
    ///
    /// Fails if the caller cancels the connection or the host cannot open a stream.
    pub fn verify_terminal(&self, canceled: impl Future<Output = ()>) -> Result<()> {
        self.until_canceled(canceled, self.open_pane_with(&[]))
            .map(drop)
    }

    async fn open_pane_with(&self, first: &[u8]) -> Result<(SendStream, RecvStream)> {
        time::timeout(OPEN_TIMEOUT, self.service(&terminal_request(first)))
            .await
            .map_err(|source| Error::Timeout("Timed out opening an Iroh pane", source))?
    }

    pub(crate) async fn service(&self, request: &[u8]) -> Result<(SendStream, RecvStream)> {
        Ok(open_service(&self.connection().await?, request).await?)
    }
}
