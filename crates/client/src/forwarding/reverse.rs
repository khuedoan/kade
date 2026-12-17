use super::{link_failure, reconnect};
use crate::connection::Client;
use crate::{Error, Result};
use kade_protocol::tunnel::{
    self, Bind, Destination, Endpoint, PortReceipt, ReverseListen, ReverseStatus,
    SSH_AGENT_SERVICE, SocketName, TcpDestination, TcpHost,
};
use kade_transport::iroh::service::open_service;
use kade_transport::iroh::{Connection, OPEN_TIMEOUT, RecvStream, SendStream, relay};
use std::fs;
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::path::PathBuf;
use tokio::net::{TcpStream, UnixStream};
use tokio::task::JoinSet;
use tokio::{io, time};

/// A listener on the host. Call [`Self::wait_until`] to route incoming connections to the local
/// target.
pub struct ReverseForward {
    connection: Connection,
    control: (SendStream, RecvStream),
    request: Vec<u8>,
    target: Target,
}

/// A foreground host listener that can rebind its original address after a disconnect.
pub struct RemoteForward {
    grant: Bind,
    mode: ReverseListen,
    active: ReverseForward,
}

#[derive(Clone)]
enum Target {
    Tcp(TcpDestination),
    Unix(PathBuf),
}

impl Client {
    /// Connect the remote loopback port to a local loopback port.
    ///
    /// # Errors
    /// Fails if the host cannot accept the request or bind the port.
    pub async fn reverse_tcp(
        &self,
        remote_port: NonZeroU16,
        local_port: NonZeroU16,
    ) -> Result<ReverseForward> {
        self.open_reverse(
            tunnel::reverse_request(remote_port).into(),
            Target::Tcp(TcpDestination::loopback(local_port)),
        )
        .await
    }

    /// Request a granted host listener and return the bound endpoint.
    ///
    /// # Errors
    /// Fails if the host cannot accept the request or bind the endpoint.
    pub async fn reverse_endpoint(
        &self,
        bind: Bind,
        destination: Destination,
    ) -> Result<(Bind, RemoteForward)> {
        let target = match destination {
            Endpoint::Tcp(tcp) => Target::Tcp(tcp),
            Endpoint::Unix(path) => Target::Unix(path.as_path().to_owned()),
        };

        let (active, receipt) = open_endpoint(self, &bind, ReverseListen::Open, target).await?;
        let (bound, mode) = match (&bind, receipt) {
            (Endpoint::Tcp(tcp), Some(receipt)) => (
                Endpoint::Tcp(tcp.with_port(receipt.port())),
                ReverseListen::Resume(receipt),
            ),
            _ => (bind.clone(), ReverseListen::Open),
        };
        Ok((
            bound,
            RemoteForward {
                grant: bind,
                mode,
                active,
            },
        ))
    }

    /// Connect the host agent listener to a local SSH agent socket.
    ///
    /// # Errors
    /// Fails for an invalid local socket or if the host cannot start the forward.
    pub async fn forward_ssh_agent(&self, socket: PathBuf) -> Result<ReverseForward> {
        self.reverse_unix(vec![SSH_AGENT_SERVICE], socket).await
    }

    /// Connect a named socket on the host to an absolute local socket path.
    ///
    /// # Errors
    /// Fails for an invalid local socket or if the host cannot start the forward.
    pub async fn reverse_socket(
        &self,
        name: SocketName,
        socket: PathBuf,
    ) -> Result<ReverseForward> {
        self.reverse_unix(name.reverse_request(), socket).await
    }

    async fn reverse_unix(&self, request: Vec<u8>, socket: PathBuf) -> Result<ReverseForward> {
        use std::os::unix::fs::FileTypeExt as _;

        if !(socket.is_absolute()
            && fs::metadata(&socket).is_ok_and(|metadata| metadata.file_type().is_socket()))
        {
            return Err(Error::SocketTarget);
        }

        self.open_reverse(request, Target::Unix(socket)).await
    }

    async fn open_reverse(&self, request: Vec<u8>, target: Target) -> Result<ReverseForward> {
        time::timeout(OPEN_TIMEOUT, async {
            let connection = self.connect_peer().await?;
            let control = open_service(&connection, &request).await?;

            Ok(ReverseForward {
                connection,
                control,
                request,
                target,
            })
        })
        .await
        .map_err(|source| Error::Timeout("Opening Iroh reverse forward timed out", source))?
    }
}

async fn open_endpoint(
    client: &Client,
    grant: &Bind,
    mode: ReverseListen,
    target: Target,
) -> Result<(ReverseForward, Option<PortReceipt>)> {
    time::timeout(OPEN_TIMEOUT, async {
        let connection = client.connect_peer().await?;
        let open = async {
            let (send, mut recv) = open_service(&connection, &mode.request(grant)).await?;
            let mut status = [0];
            recv.read_exact(&mut status).await?;
            match status[0] {
                ReverseStatus::BOUND => {}
                ReverseStatus::IN_USE => return Err(Error::ForwardAddressInUse),
                _ => return Err(Error::UnexpectedReply),
            }

            let receipt = if matches!(grant, Endpoint::Tcp(tcp) if tcp.address().port() == 0) {
                let mut bytes = [0; PortReceipt::LEN];
                recv.read_exact(&mut bytes).await?;
                let receipt = PortReceipt::decode(bytes).ok_or(Error::ForwardPort)?;
                if let ReverseListen::Resume(previous) = mode
                    && previous.port() != receipt.port()
                {
                    return Err(Error::ForwardPort);
                }
                Some(receipt)
            } else {
                None
            };
            Ok(((send, recv), receipt))
        };
        let (control, receipt) = open
            .await
            .map_err(|error| link_failure(&connection, error))?;
        Ok((
            ReverseForward {
                connection,
                control,
                request: grant.reverse_request(),
                target,
            },
            receipt,
        ))
    })
    .await
    .map_err(|source| Error::Timeout("Opening Iroh reverse forward timed out", source))?
}

impl RemoteForward {
    /// Stop the host listener and wait for cleanup if the connection is still open.
    ///
    /// # Errors
    /// Fails if the connected publisher fails to confirm cleanup.
    pub async fn close(self) -> Result<()> {
        self.active.close_endpoint().await
    }

    /// Serve incoming connections. Reopen the same address after a disconnect.
    ///
    /// # Errors
    /// Fails if the host denies access or cannot restore the original address.
    pub async fn wait_until(
        self,
        client: &Client,
        stopping: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        let Self {
            grant,
            mode,
            mut active,
        } = self;
        let target = active.target.clone();
        tokio::pin!(stopping);

        loop {
            match active.accept_until(&mut stopping).await {
                Ok(result) => return result.and(active.close_endpoint().await),
                Err(error) => match link_failure(&active.connection, error) {
                    Error::ForwardDisconnected => drop(active),
                    error => return Err(error),
                },
            }
            active = tokio::select! {
                biased;
                result = &mut stopping => return result,
                next = reconnect(|| open_endpoint(client, &grant, mode, target.clone())) => next?.0,
            };
        }
    }
}

impl ReverseForward {
    async fn stop(&mut self) -> Result<()> {
        let (send, recv) = &mut self.control;
        send.finish()?;
        wait_for_close(recv).await
    }

    async fn close_endpoint(mut self) -> Result<()> {
        match self.stop().await {
            Err(error) => match link_failure(&self.connection, error) {
                Error::ForwardDisconnected => Ok(()),
                error => Err(error),
            },
            result => result,
        }
    }

    /// Serve incoming connections until the stop signal arrives or the host disconnects.
    ///
    /// # Errors
    /// Fails if the stop signal reports an error or the control connection closes unexpectedly.
    pub async fn wait_until(mut self, stopping: impl Future<Output = Result<()>>) -> Result<()> {
        let result = self.accept_until(stopping).await?;
        self.stop().await?;
        result
    }

    async fn accept_until<T>(&mut self, stopping: impl Future<Output = T>) -> Result<T> {
        let mut streams = JoinSet::<Result<()>>::new();
        let limit = relay::slots();
        tokio::pin!(stopping);

        let result = loop {
            tokio::select! {
                biased;
                result = &mut stopping => break Ok(result),
                notice = relay::control_end(&mut self.control.1) => {
                    break notice.map_err(Error::from).and(Err(Error::ReverseClosed));
                }
                result = streams.join_next(), if !streams.is_empty() => {
                    if let Some(Ok(Err(error))) = result {
                        tracing::debug!(disconnected = error.disconnected(), "Reverse forward closed");
                    }
                }
                incoming = self.connection.accept_stream() => {
                    let stream = match incoming {
                        Ok(stream) => stream,
                        Err(error) => break Err(error.into()),
                    };
                    let Some((permit, send, recv)) = relay::admit(&limit, stream) else {
                        continue;
                    };

                    let request = self.request.clone();
                    let target = self.target.clone();
                    streams.spawn(async move {
                        let _permit = permit;
                        connect_local(send, recv, &request, target).await
                    });
                }
            }
        };

        streams.shutdown().await;
        result
    }
}

async fn wait_for_close(recv: &mut RecvStream) -> Result<()> {
    Ok(time::timeout(OPEN_TIMEOUT, relay::control_end(recv))
        .await
        .map_err(|source| Error::Timeout("Closing Iroh reverse forward timed out", source))??)
}

async fn connect_local(
    mut send: SendStream,
    mut recv: RecvStream,
    expected: &[u8],
    target: Target,
) -> Result<()> {
    trait LocalStream: io::AsyncRead + io::AsyncWrite + Send + Unpin {}

    impl<T: io::AsyncRead + io::AsyncWrite + Send + Unpin> LocalStream for T {}

    let mut request = vec![0; expected.len()];
    let local = time::timeout(OPEN_TIMEOUT, async {
        recv.read_exact(&mut request).await?;
        if request != expected {
            return Err(Error::ReverseRequest);
        }

        let stream: Box<dyn LocalStream> = match target {
            Target::Tcp(tcp) => {
                let port = tcp.port().get();
                let stream = match tcp.host() {
                    TcpHost::Ip(ip) => TcpStream::connect(SocketAddr::new(*ip, port)).await?,
                    TcpHost::Name(name) => TcpStream::connect((name.as_ref(), port)).await?,
                };
                Box::new(stream)
            }
            Target::Unix(socket) => Box::new(UnixStream::connect(socket).await?),
        };
        Ok::<_, Error>(stream)
    })
    .await
    .map_err(|source| Error::Timeout("Opening the local reverse forward target timed out", source))
    .and_then(|result| result);

    let local = match local {
        Ok(local) => local,
        Err(error) => {
            send.write_all(&[1]).await?;
            send.finish()?;
            return Err(error);
        }
    };

    send.write_all(&[0]).await?;
    Ok(relay::bridge(send, recv, local).await?)
}
