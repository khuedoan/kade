//! Share one device identity and its endpoints. Hold a relay route while anyone dials through it.

pub mod address;
mod connection;
mod error;
pub mod identity;
pub mod listener;
#[cfg(target_os = "macos")]
pub mod publisher;
pub mod relay;
mod relays;
pub mod service;
mod stream;
pub mod transfer;

use crate::policy::{DevicePolicy, Feature};
pub use connection::{CloseReason, Connection, ConnectionState, PathKind};
pub use error::Error;
use error::Result;
use iroh::address_lookup::{DnsAddressLookup, PkarrPublisher, PkarrResolver};
use iroh::endpoint::{BindOpts, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, RelayUrl};
pub use iroh::{EndpointId, SecretKey, Signature};
use relays::RelayRoutes;
use service::Protocol;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
pub use stream::{ReadLimit, Reader, RecvStream, SendStream, Writer};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::OnceCell;

/// Deadline for the first service reply on an Iroh stream.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

/// Create the two-worker runtime for Iroh network and timer tasks.
///
/// # Errors
/// Fails if Tokio cannot start the runtime.
pub fn runtime() -> Result<Runtime> {
    Ok(Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}

/// Accept workspace and pairing connections. The default relay mode also publishes the
/// address so that clients can find the endpoint by its key.
///
/// # Errors
/// Fails if the endpoint cannot bind the requested port.
pub async fn listen(
    key: SecretKey,
    relays: RelayMode,
    port: Option<NonZeroU16>,
) -> Result<Endpoint> {
    listen_for(key, relays, port, &Protocol::PUBLISHER).await
}

async fn listen_for(
    key: SecretKey,
    relays: RelayMode,
    port: Option<NonZeroU16>,
    protocols: &[Protocol],
) -> Result<Endpoint> {
    let policy = DevicePolicy::load()?;
    policy.require(Feature::RemoteAccess)?;
    let mut builder = Endpoint::builder(presets::Minimal);
    if matches!(relays, RelayMode::Default) {
        policy.require(Feature::PublicDiscovery)?;
        builder = builder.address_lookup(PkarrPublisher::n0_dns());
    }
    let mut endpoint = builder
        .secret_key(key)
        .alpns(
            protocols
                .iter()
                .filter(|protocol| policy.permits(protocol.feature()))
                .map(|protocol| protocol.alpn().to_vec())
                .collect(),
        )
        .relay_mode(relays);

    if let Some(port) = port {
        endpoint = endpoint
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::UNSPECIFIED, port.get()))?
            .bind_addr_with_opts(
                (Ipv6Addr::UNSPECIFIED, port.get()),
                BindOpts::default().set_is_required(false),
            )?;
    }

    Ok(endpoint.bind().await?)
}

/// This computer's side of every outgoing connection. Endpoints start on first use.
pub struct Device {
    key: SecretKey,
    relays: Arc<RelayRoutes>,
    endpoint: OnceCell<Endpoint>,
    discovery: OnceCell<Endpoint>,
    closed: AtomicBool,
    rt: Runtime,
}

impl Device {
    /// Open the local device identity for outgoing connections.
    ///
    /// # Errors
    /// Fails on a key file or runtime error.
    pub fn local() -> Result<Self> {
        Self::try_new(identity::device_key()?)
    }

    /// Prepare a device without any network activity.
    ///
    /// # Errors
    /// Fails if the runtime cannot start.
    pub fn try_new(key: SecretKey) -> Result<Self> {
        Ok(Self {
            key,
            relays: Arc::default(),
            endpoint: OnceCell::new(),
            discovery: OnceCell::new(),
            closed: AtomicBool::new(false),
            rt: runtime()?,
        })
    }

    /// Dial private routes through an endpoint that is already bound.
    ///
    /// # Errors
    /// Fails if the runtime cannot start.
    pub fn with_endpoint(endpoint: &Endpoint) -> Result<Self> {
        Ok(Self {
            endpoint: OnceCell::from(endpoint.clone()),
            ..Self::try_new(endpoint.secret_key().clone())?
        })
    }

    /// The public key that hosts authorize.
    #[must_use]
    pub fn id(&self) -> EndpointId {
        self.key.public()
    }

    /// Runs the connections. Block on it only from an ordinary thread.
    #[must_use]
    pub const fn runtime(&self) -> &Runtime {
        &self.rt
    }

    /// Whether some route currently holds this relay open.
    pub async fn has_relay(&self, relay: &RelayUrl) -> bool {
        self.relays.is_installed(relay).await
    }

    /// Close every connection and refuse new ones. Repeated calls have no effect.
    ///
    /// # Panics
    /// Panics if the caller blocks on a live endpoint from an asynchronous runtime.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        for endpoint in [self.endpoint.get(), self.discovery.get()]
            .into_iter()
            .flatten()
        {
            self.rt.block_on(endpoint.close());
        }
    }

    async fn endpoint(&self, target: &EndpointAddr, discover: bool) -> Result<&Endpoint> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }

        let slot = if discover {
            &self.discovery
        } else {
            &self.endpoint
        };
        let endpoint = slot
            .get_or_try_init(|| async {
                let builder = Endpoint::builder(presets::Minimal).secret_key(self.key.clone());
                let builder = if discover {
                    builder
                        .address_lookup(PkarrResolver::n0_dns())
                        .address_lookup(DnsAddressLookup::n0_dns())
                        .relay_mode(RelayMode::Default)
                } else {
                    builder.relay_mode(RelayMode::custom([]))
                };
                builder.bind().await
            })
            .await?;

        if self.closed.load(Ordering::Acquire) {
            endpoint.close().await;
            return Err(Error::Closed);
        }

        self.relays.install(endpoint, target).await;
        Ok(endpoint)
    }
}

/// The way from this device to one host. Dropping the last route through a relay removes it.
pub struct Route {
    device: Arc<Device>,
    address: EndpointAddr,
}

impl Route {
    /// Reserve the relays in this address without dialing.
    #[must_use]
    pub fn new(device: Arc<Device>, address: EndpointAddr) -> Self {
        device.relays.retain(&address);
        Self { device, address }
    }

    /// The address before any hints.
    #[must_use]
    pub const fn address(&self) -> &EndpointAddr {
        &self.address
    }

    /// The device that dials this route.
    #[must_use]
    pub const fn device(&self) -> &Arc<Device> {
        &self.device
    }

    /// Dial the host for one protocol name. Hints are extra addresses to try.
    ///
    /// # Errors
    /// Fails if the device is closed or the host does not answer.
    pub async fn connect(&self, hints: &[SocketAddr], protocol: Protocol) -> Result<Connection> {
        let policy = DevicePolicy::load()?;
        policy.require(protocol.feature())?;
        let address = hints
            .iter()
            .fold(self.address.clone(), |to, hint| to.with_ip_addr(*hint));
        if address.addrs.is_empty() {
            policy.require(Feature::PublicDiscovery)?;
        }
        let discover = self.address.addrs.is_empty() && policy.permits(Feature::PublicDiscovery);
        let endpoint = self.device.endpoint(&address, discover).await?;
        endpoint.connect(address, protocol.alpn()).await?.try_into()
    }
}

impl Drop for Route {
    fn drop(&mut self) {
        let released = self.device.relays.release(&self.address);
        if !released.is_empty()
            && let Some(endpoint) = self.device.endpoint.get()
        {
            let endpoint = endpoint.clone();
            let relays = Arc::clone(&self.device.relays);
            let cleanup = async move { relays.remove_unused(&endpoint, released).await };
            self.device.rt.spawn(cleanup);
        }
    }
}
