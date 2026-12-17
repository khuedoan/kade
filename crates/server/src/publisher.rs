//! Publish the terminal workspace service.

mod access;
mod approval;
pub mod bootstrap;
mod error;
mod files;
mod forward;
mod local;
#[cfg(target_os = "macos")]
mod public_identity;
mod reverse;
mod shared;
mod store;
#[cfg(test)]
mod tests;
mod workspace;

use access::Access;
pub use access::{Confirmations, InvitationMode, PairingEvent, paired_devices, revoke_device};
pub use error::Error;
use error::Result;
pub use files::named::{UploadGrantSource, WriteGrant, WriteGrantKind, WriteGrants};
pub use forward::EndpointGrants;
#[cfg(test)]
use iroh::Endpoint;
use kade_paths::transfer::merge::BatchReceiver;
use kade_protocol::filesystem::{
    BRACKET_SELECTION_SERVICE, DOWNLOAD_CHECK_SERVICE, DOWNLOAD_SERVICE, FILE_SELECTION_SERVICE,
    MAX_BATCH_ITEMS, PREVIEW_SERVICE, SelectionSyntax, UPLOAD_SERVICE,
};
use kade_protocol::shared::SERVICE;
use kade_protocol::terminal::TERMINAL_SERVICE;
use kade_protocol::tunnel::{
    CHECK_ENDPOINT_SERVICE, DIAL_ENDPOINT_SERVICE, REVERSE_ENDPOINT_SERVICE, REVERSE_SERVICE,
    REVERSE_SOCKET_SERVICE, SOCKET_NAME_LIMIT, SOCKET_SERVICE, SSH_AGENT_SERVICE, SSH_AGENT_SOCKET,
    SocketName, TCP_SERVICE,
};
use kade_transport::iroh::listener::{Listener, Network};
use kade_transport::iroh::service::Protocol;
use kade_transport::iroh::{
    CloseReason, Connection, EndpointId, RecvStream, SecretKey, SendStream, relay,
};
use kade_transport::policy::{DevicePolicy, Feature};
use shared::Shared;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{fs, io as std_io};
use tokio::net::UnixStream;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::{io, task, time};

const WORKSPACE_SOCKET: &str = "tty.sock";

/// Local resources that a connected device may use.
pub struct Services {
    /// Private directory of the running workspace.
    pub workspace: PathBuf,
    /// Host loopback ports that clients can connect to.
    pub forward: HashSet<NonZeroU16>,
    /// Names that clients can use in place of host socket paths.
    pub sockets: HashMap<SocketName, PathBuf>,
    /// Host loopback ports that clients can listen on.
    pub reverse: HashSet<NonZeroU16>,
    /// Names reserved for listeners in the workspace directory.
    pub reverse_sockets: HashSet<SocketName>,
    /// Exact address and path grants for foreground forwards.
    pub endpoints: EndpointGrants,
    /// Private directories available as named destinations.
    pub writes: WriteGrants,
    /// Owner command for named upload grants on this publisher.
    pub upload_grant_source: UploadGrantSource,
    /// Permit a client to provide its SSH agent to the host.
    pub ssh_agent: bool,
}

impl Services {
    fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            forward: HashSet::new(),
            sockets: HashMap::new(),
            reverse: HashSet::new(),
            reverse_sockets: HashSet::new(),
            endpoints: EndpointGrants::default(),
            writes: WriteGrants::default(),
            upload_grant_source: UploadGrantSource::Manual,
            ssh_agent: false,
        }
    }
}

/// Device access for one publisher. By default no device has access.
#[derive(Default)]
pub struct Devices {
    /// Grant these IDs access until this publisher exits.
    pub allowed: HashSet<EndpointId>,
    /// Use the device list on disk and track changes while serving.
    pub paired: bool,
    /// Offer one pairing. This also enables the device list on disk.
    pub invitation: Option<InvitationMode>,
}

fn publisher_lock(workspace: &Path) -> Result<fs::File> {
    kade_paths::check_private_directory(workspace)?;
    kade_paths::lock(&workspace.join("publisher.lock")).map_err(Error::Lock)
}

const HANDSHAKE_LIMIT: usize = 64;

/// A bound workspace publisher. Dropping it releases the exclusive workspace lock.
pub struct Publisher {
    listener: Listener,
    services: Services,
    access: Arc<Mutex<Access>>,
    shared: Shared,
    address: String,
    events: Option<mpsc::Receiver<PairingEvent>>,
    stop: local::Stop,
    _lock: fs::File,
}

impl Publisher {
    /// Bind the endpoint and prepare the address before accepting any requests.
    ///
    /// # Errors
    /// Fails if the workspace is unavailable, device access is disabled, or binding fails.
    pub async fn bind(
        services: Services,
        devices: Devices,
        network: Network,
        port: Option<NonZeroU16>,
    ) -> Result<Self> {
        let Devices {
            allowed,
            paired,
            invitation,
        } = devices;
        if invitation.is_some() {
            DevicePolicy::load()?.require(Feature::Pairing)?;
        }
        let mut access = if paired || invitation.is_some() {
            Access::open(allowed, kade_paths::device_grants()?)?
        } else {
            Access::manual(allowed)
        };
        if !access.has_devices() && invitation.is_none() {
            return Err(Error::NoAccess);
        }

        let lock = publisher_lock(&services.workspace)?;
        local::workspace_socket(&services.workspace.join(WORKSPACE_SOCKET))?;

        let shared = Shared::new(kade_paths::shared_hosts()?);
        let listener = Listener::bind(network, port, HANDSHAKE_LIMIT).await?;
        let address = listener
            .advertise(invitation, |mode| access.invite(mode))
            .await?;

        Ok(Self {
            listener,
            services,
            events: access.notifications(),
            access: Arc::new(Mutex::new(access)),
            shared,
            address,
            stop: local::Stop::listen()?,
            _lock: lock,
        })
    }

    /// The public address or the single-use invitation requested at bind time.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Serve admitted devices until the process receives an interrupt or termination signal.
    pub async fn serve(mut self) {
        tokio::select! {
            () = serve_with_shared(&self.listener, self.services, self.access, self.shared) => (),
            () = self.stop.wait() => (),
        }
        self.listener.close().await;
    }
}

#[cfg(test)]
async fn serve(endpoint: &Endpoint, dir: PathBuf, allowed: HashSet<EndpointId>) {
    let access = Access::manual(allowed);
    serve_with_access(endpoint, Services::new(dir), access).await;
}

#[cfg(test)]
async fn serve_with_access(endpoint: &Endpoint, services: Services, access: Access) {
    let shared = Shared::new(services.workspace.join("shared-hosts.json"));
    let listener = Listener::from_endpoint(endpoint.clone(), HANDSHAKE_LIMIT);
    serve_with_shared(&listener, services, Arc::new(Mutex::new(access)), shared).await;
}

async fn refresh_devices(access: Arc<Mutex<Access>>, changes: &watch::Sender<()>) {
    let refresh =
        task::spawn_blocking(move || access.lock().expect("device access mutex").refresh());
    match refresh.await {
        Ok(true) => changes.send_replace(()),
        Ok(false) => {}
        Err(error) => tracing::warn!(panicked = error.is_panic(), "Cannot refresh paired devices"),
    }
}

async fn serve_with_shared(
    listener: &Listener,
    services: Services,
    access: Arc<Mutex<Access>>,
    shared: Shared,
) {
    if let Err(error) = BatchReceiver::Publisher.reserve_descriptors(MAX_BATCH_ITEMS) {
        tracing::debug!(%error, "Cannot raise the publisher file descriptor limit");
    }

    let recovery_workspace = services.workspace.clone();
    let recovery_grants = services.writes.clone();
    let recovery_identity = listener.signing_key().clone();
    if let Err(error) = task::spawn_blocking(move || {
        files::named::recover(&recovery_workspace, &recovery_grants, &recovery_identity);
    })
    .await
    {
        tracing::warn!(%error, "Upload staging recovery did not finish");
    }
    #[cfg(target_os = "macos")]
    let workspace = services.workspace.clone();
    let connections = serve_connections(listener, services, access, shared);
    #[cfg(target_os = "macos")]
    {
        tokio::pin!(connections);
        tokio::select! {
            () = &mut connections => (),
            () = public_identity::serve(&workspace, listener.public_id()) => connections.await,
        }
    }
    #[cfg(target_os = "linux")]
    connections.await;
}

async fn serve_connections(
    listener: &Listener,
    services: Services,
    access: Arc<Mutex<Access>>,
    shared: Shared,
) {
    let tracks_devices = access.lock().expect("device access mutex").tracks_devices();

    let shared = Arc::new(shared);
    let (changes, _) = watch::channel(());
    let mut refresh = time::interval(Duration::from_secs(1));
    let services = Arc::new(services);
    let identity = Arc::new(listener.signing_key().clone());

    let pairings = Arc::new(Semaphore::new(8));
    let slots = Arc::new(Semaphore::new(64));

    loop {
        let incoming = tokio::select! {
            _ = refresh.tick(), if tracks_devices => {
                refresh_devices(Arc::clone(&access), &changes).await;
                continue;
            }
            incoming = listener.accept() => match incoming {
                Some(incoming) => incoming,
                None => break,
            },
        };

        let access = Arc::clone(&access);
        let services = Arc::clone(&services);
        let identity = Arc::clone(&identity);
        let shared = Arc::clone(&shared);
        let slots = Arc::clone(&slots);
        let pairings = Arc::clone(&pairings);
        let changes = changes.subscribe();

        tokio::spawn(async move {
            let Some(conn) = incoming.authenticate().await else {
                return;
            };

            match conn.protocol() {
                Protocol::Workspace => {}
                Protocol::AccountDirectory => {
                    conn.close(CloseReason::Denied);
                    return;
                }
                Protocol::Pair(mode) => {
                    let Ok(_permit) = pairings.try_acquire_owned() else {
                        conn.close(CloseReason::PairingBusy);
                        return;
                    };

                    match approval::pair(&conn, mode, Arc::clone(&access)).await {
                        Ok(true) if mode == InvitationMode::Automatic => (),
                        Ok(_) => return,
                        Err(_) => {
                            conn.close(CloseReason::PairingFailed);
                            return;
                        }
                    }
                }
            }

            if !access
                .lock()
                .expect("device access mutex")
                .allows(&conn.peer())
            {
                conn.close(CloseReason::Denied);
                return;
            }
            let Ok(_permit) = slots.try_acquire_owned() else {
                conn.close(CloseReason::Busy);
                return;
            };

            handle_connection(conn, services, identity, shared, access, changes).await;
        });
    }
}

async fn handle_connection(
    conn: Connection,
    services: Arc<Services>,
    identity: Arc<SecretKey>,
    shared: Arc<Shared>,
    access: Arc<Mutex<Access>>,
    mut changes: watch::Receiver<()>,
) {
    let streams = relay::slots();

    loop {
        let incoming = tokio::select! {
            result = changes.changed() => {
                if result.is_err() {
                    conn.close(CloseReason::Shutdown);
                    break;
                }

                None
            }
            incoming = conn.accept_stream() => match incoming {
                Ok(stream) => Some(stream),
                Err(_) => break,
            },
        };

        if !access
            .lock()
            .expect("device access mutex")
            .allows(&conn.peer())
        {
            conn.close(CloseReason::Revoked);
            break;
        }
        let Some(stream) = incoming else {
            continue;
        };
        let Some((permit, send, recv)) = relay::admit(&streams, stream) else {
            continue;
        };

        let services = Arc::clone(&services);
        let identity = Arc::clone(&identity);
        let shared = Arc::clone(&shared);
        let connection = conn.clone();

        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = bridge(&services, &identity, shared, connection, send, recv).await {
                tracing::debug!(reason = e.as_ref(), "Service stream closed");
            }
        });
    }
}

async fn bridge(
    services: &Services,
    identity: &SecretKey,
    shared: Arc<Shared>,
    connection: Connection,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let mut kind = [0];
    time::timeout(Duration::from_secs(5), recv.read_exact(&mut kind)).await??;

    match kind[0] {
        TERMINAL_SERVICE => workspace::relay(services, connection.peer(), send, recv).await,
        TCP_SERVICE => forward::dial_loopback(&services.forward, send, recv).await,
        SOCKET_SERVICE => {
            let path = read_socket_name(&mut recv)
                .await?
                .and_then(|name| services.sockets.get(&name));
            let Some(path) = path else {
                return reject(&mut send).await;
            };

            let backend = time::timeout(Duration::from_secs(5), UnixStream::connect(path))
                .await
                .ok()
                .and_then(std_io::Result::ok);
            relay(send, recv, backend).await
        }
        REVERSE_SERVICE => reverse::listen(&services.reverse, connection, send, recv).await,
        SSH_AGENT_SERVICE if services.ssh_agent => {
            reverse::listen_unix(
                &services.workspace,
                SSH_AGENT_SOCKET,
                &[SSH_AGENT_SERVICE],
                connection,
                send,
                recv,
            )
            .await
        }
        REVERSE_SOCKET_SERVICE => {
            let name = read_socket_name(&mut recv)
                .await?
                .filter(|name| services.reverse_sockets.contains(name));
            let Some(name) = name else {
                return reject(&mut send).await;
            };

            reverse::listen_unix(
                &services.workspace,
                &format!("reverse-{name}.sock"),
                &name.reverse_request(),
                connection,
                send,
                recv,
            )
            .await
        }
        DIAL_ENDPOINT_SERVICE => {
            services
                .endpoints
                .dial(forward::Action::Connect, send, recv)
                .await
        }
        CHECK_ENDPOINT_SERVICE => {
            services
                .endpoints
                .dial(forward::Action::Check, send, recv)
                .await
        }
        REVERSE_ENDPOINT_SERVICE => {
            services
                .endpoints
                .listen(identity, connection, send, recv)
                .await
        }
        UPLOAD_SERVICE => Ok(files::named::receive(
            &services.writes,
            services.upload_grant_source,
            &services.workspace,
            connection.peer(),
            identity,
            send,
            recv,
        )
        .await?),
        DOWNLOAD_SERVICE | PREVIEW_SERVICE => {
            Ok(files::receive_download(send, recv, kind[0] == PREVIEW_SERVICE).await?)
        }
        FILE_SELECTION_SERVICE | BRACKET_SELECTION_SERVICE => {
            let syntax = if kind[0] == BRACKET_SELECTION_SERVICE {
                SelectionSyntax::PreferBracketNames
            } else {
                SelectionSyntax::Wildcard
            };
            Ok(files::selection::receive(send, recv, syntax).await?)
        }
        DOWNLOAD_CHECK_SERVICE => Ok(files::receive_download_check(send, recv).await?),
        SERVICE => shared::serve(shared, send, recv).await,
        _ => reject(&mut send).await,
    }
}

async fn read_socket_name(recv: &mut RecvStream) -> Result<Option<SocketName>> {
    let mut length = [0];
    time::timeout(Duration::from_secs(5), recv.read_exact(&mut length)).await??;
    let length = usize::from(length[0]);
    if length == 0 || length > SOCKET_NAME_LIMIT {
        return Ok(None);
    }

    let mut name = [0; SOCKET_NAME_LIMIT];
    let name = &mut name[..length];
    time::timeout(Duration::from_secs(5), recv.read_exact(name)).await??;
    Ok(str::from_utf8(name).ok().and_then(|name| name.parse().ok()))
}

async fn reject(send: &mut SendStream) -> Result<()> {
    send.write_all(&[1]).await?;
    send.finish()?;
    Ok(())
}

async fn relay(
    mut send: SendStream,
    recv: RecvStream,
    backend: Option<impl io::AsyncRead + io::AsyncWrite + Unpin>,
) -> Result<()> {
    let Some(backend) = backend else {
        return reject(&mut send).await;
    };

    send.write_all(&[0]).await?;
    Ok(relay::bridge(send, recv, backend).await?)
}
