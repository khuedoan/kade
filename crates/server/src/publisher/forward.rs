use super::{Error, Result, reject, relay, reverse};
use kade_protocol::tunnel::{
    Bind, Destination, ENDPOINT_LIMIT, Endpoint, PortReceipt, ReverseListen, ReverseStatus, TcpHost,
};
use kade_transport::ForwardSocket;
use kade_transport::iroh::{
    Connection, EndpointId, OPEN_TIMEOUT, RecvStream, SecretKey, SendStream, Signature,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;
use std::str::FromStr;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream, lookup_host};
use tokio::time;

/// Exact forward grants for the lifetime of one publisher.
#[derive(Default)]
pub struct EndpointGrants {
    destinations: HashMap<Destination, Granted<Vec<SocketAddr>>>,
    listeners: HashMap<Bind, Granted<SocketAddr>>,
}

pub(super) enum Action {
    Check,
    Connect,
}

enum Granted<Tcp> {
    Tcp(Tcp),
    Unix(ForwardSocket),
}

pub(super) async fn dial_loopback(
    allowed: &HashSet<NonZeroU16>,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let deadline = Duration::from_secs(5);
    let mut port = [0; 2];
    time::timeout(deadline, recv.read_exact(&mut port)).await??;
    let Some(port) =
        NonZeroU16::new(u16::from_be_bytes(port)).filter(|port| allowed.contains(port))
    else {
        return reject(&mut send).await;
    };

    let backend = time::timeout(deadline, async {
        match TcpStream::connect((Ipv4Addr::LOCALHOST, port.get())).await {
            Ok(stream) => Ok(stream),
            Err(_) => TcpStream::connect((Ipv6Addr::LOCALHOST, port.get())).await,
        }
    })
    .await
    .ok()
    .and_then(io::Result::ok);
    relay(send, recv, backend).await
}

impl EndpointGrants {
    /// Prepare the configured grants. Resolve names only at publisher startup.
    ///
    /// # Errors
    /// Fails if a name cannot resolve or a socket directory is unsafe.
    pub async fn try_new(
        destinations: impl IntoIterator<Item = Destination>,
        listeners: impl IntoIterator<Item = Bind>,
    ) -> Result<Self> {
        let mut grants = Self::default();

        for destination in destinations {
            let resolved = match &destination {
                Endpoint::Tcp(tcp) => {
                    let port = tcp.port().get();
                    let addresses = match tcp.host() {
                        TcpHost::Ip(ip) => vec![SocketAddr::new(*ip, port)],
                        TcpHost::Name(name) => {
                            time::timeout(OPEN_TIMEOUT, lookup_host((name.as_ref(), port)))
                                .await??
                                .filter(|address| {
                                    !address.ip().is_unspecified() && !address.ip().is_multicast()
                                })
                                .collect()
                        }
                    };
                    if addresses.is_empty() {
                        return Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            format!("No usable address for {destination}"),
                        )
                        .into());
                    }
                    Granted::Tcp(addresses)
                }
                Endpoint::Unix(path) => Granted::Unix(ForwardSocket::try_new(path.as_path())?),
            };
            if grants.destinations.insert(destination, resolved).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Duplicate destination grant",
                )
                .into());
            }
        }

        for listener in listeners {
            let address = match &listener {
                Endpoint::Tcp(tcp) => Granted::Tcp(tcp.address()),
                Endpoint::Unix(path) => Granted::Unix(ForwardSocket::try_new(path.as_path())?),
            };
            if grants.listeners.insert(listener, address).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Duplicate listener grant",
                )
                .into());
            }
        }

        Ok(grants)
    }

    pub(super) async fn dial(
        &self,
        action: Action,
        mut send: SendStream,
        mut recv: RecvStream,
    ) -> Result<()> {
        let Some(resolved) = read_endpoint::<Destination>(&mut recv)
            .await?
            .and_then(|destination| self.destinations.get(&destination))
        else {
            return reject(&mut send).await;
        };

        if matches!(action, Action::Check) {
            if let Granted::Unix(socket) = resolved
                && socket.check_location().is_err()
            {
                return reject(&mut send).await;
            }
            send.write_all(&[0]).await?;
            send.finish()?;
            return Ok(());
        }

        match resolved {
            Granted::Tcp(addresses) => {
                relay(
                    send,
                    recv,
                    connect(TcpStream::connect(addresses.as_slice())).await,
                )
                .await
            }
            Granted::Unix(socket) => {
                let Ok(path) = socket.target() else {
                    return reject(&mut send).await;
                };
                relay(send, recv, connect(UnixStream::connect(path)).await).await
            }
        }
    }

    pub(super) async fn listen(
        &self,
        identity: &SecretKey,
        connection: Connection,
        mut send: SendStream,
        mut recv: RecvStream,
    ) -> Result<()> {
        let Some(bind) = read_endpoint::<Bind>(&mut recv).await? else {
            return reject(&mut send).await;
        };
        let Some(resolved) = self.listeners.get(&bind) else {
            return reject(&mut send).await;
        };
        let Some(mode) = time::timeout(OPEN_TIMEOUT, read_reverse_listen(&mut recv)).await?? else {
            return reject(&mut send).await;
        };
        let request = bind.reverse_request();

        let result = match resolved {
            Granted::Tcp(address) => {
                let address = match mode {
                    ReverseListen::Open => *address,
                    ReverseListen::Resume(receipt) => {
                        if address.port() != 0
                            || identity
                                .public()
                                .verify(
                                    &port_assignment(connection.peer(), &request, receipt.port()),
                                    &Signature::from_bytes(&receipt.signature()),
                                )
                                .is_err()
                        {
                            return reject(&mut send).await;
                        }
                        let mut address = *address;
                        address.set_port(receipt.port().get());
                        address
                    }
                };
                let listener = match TcpListener::bind(address).await {
                    Ok(listener) => listener,
                    Err(error) => return reject_bind(&mut send, error).await,
                };
                let mut ready = vec![ReverseStatus::BOUND];
                match (mode, address.port()) {
                    (ReverseListen::Resume(receipt), _) => ready.extend(receipt.encode()),
                    (ReverseListen::Open, 0) => {
                        let port = NonZeroU16::new(listener.local_addr()?.port())
                            .ok_or_else(|| io::Error::other("Missing bound port"))?;
                        let signature =
                            identity.sign(&port_assignment(connection.peer(), &request, port));
                        ready.extend(PortReceipt::new(port, signature.to_bytes()).encode());
                    }
                    (ReverseListen::Open, _) => {}
                }
                reverse::serve_listener(connection, &mut send, recv, &request, &ready, || {
                    listener.accept()
                })
                .await
            }
            Granted::Unix(socket) => {
                if !matches!(mode, ReverseListen::Open) {
                    return reject(&mut send).await;
                }
                let (listener, _path) = match socket.bind() {
                    Ok(socket) => socket,
                    Err(error) => return reject_bind(&mut send, error).await,
                };
                let listener = UnixListener::from_std(listener)?;
                reverse::serve_listener(
                    connection,
                    &mut send,
                    recv,
                    &request,
                    &[ReverseStatus::BOUND],
                    || listener.accept(),
                )
                .await
            }
        };

        send.finish()?;
        result
    }
}

async fn reject_bind(send: &mut SendStream, error: io::Error) -> Result<()> {
    if matches!(
        error.kind(),
        io::ErrorKind::AddrInUse | io::ErrorKind::AlreadyExists
    ) {
        send.write_all(&[0, ReverseStatus::IN_USE]).await?;
        send.finish()?;
    } else {
        reject(send).await?;
    }
    Err(Error::Io(error))
}

fn port_assignment(peer: EndpointId, request: &[u8], port: NonZeroU16) -> Vec<u8> {
    [
        b"Kade reverse port assignment v1\0",
        peer.as_bytes().as_slice(),
        request,
        &port.get().to_be_bytes(),
    ]
    .concat()
}

async fn read_reverse_listen(recv: &mut RecvStream) -> Result<Option<ReverseListen>> {
    let mut mode = [0];
    recv.read_exact(&mut mode).await?;
    match mode[0] {
        ReverseListen::OPEN => Ok(Some(ReverseListen::Open)),
        ReverseListen::RESUME => {
            let mut receipt = [0; PortReceipt::LEN];
            recv.read_exact(&mut receipt).await?;
            Ok(PortReceipt::decode(receipt).map(ReverseListen::Resume))
        }
        _ => Ok(None),
    }
}

async fn connect<T>(dial: impl Future<Output = io::Result<T>>) -> Option<T> {
    time::timeout(OPEN_TIMEOUT, dial)
        .await
        .ok()
        .and_then(io::Result::ok)
}

async fn read_endpoint<T: FromStr>(recv: &mut RecvStream) -> Result<Option<T>> {
    time::timeout(OPEN_TIMEOUT, async {
        let mut len = [0; 2];
        recv.read_exact(&mut len).await?;
        let len = usize::from(u16::from_be_bytes(len));
        if len == 0 || len > ENDPOINT_LIMIT {
            return Ok(None);
        }

        let mut buffer = [0; ENDPOINT_LIMIT];
        let bytes = &mut buffer[..len];
        recv.read_exact(bytes).await?;
        Ok(str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.parse().ok()))
    })
    .await?
}
