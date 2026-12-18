//! A ready frame switches a tunnel to raw duplex I/O. Closing its owner cancels both directions.

use super::provider::{CallContext, Provider, Service, ServiceReply};
use crate::admission::Caller;
use crate::{Error, Result};
use async_io::{Async, Timer, block_on};
use futures_lite::future::{or, try_zip};
use futures_lite::io::{AsyncWriteExt as _, copy};
use kade_protocol::api::block::service::TunnelEndpoint;
use kade_protocol::api::block::{BlockMethod, BlockStream, ServiceSpec};
use kade_protocol::frame;
use kade_session::BlockId;
use kade_transport::local::UnixStream as Stream;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum RestartableTunnel {
    Dial { port: NonZeroU16 },
    Listen { port: NonZeroU16 },
}

impl RestartableTunnel {
    pub(crate) fn restore(self, block: BlockId) -> Service {
        match self {
            Self::Dial { port } => Service::dial(Caller::Local, port),
            Self::Listen { port } => match Service::listen(Caller::Local, Some(port)) {
                Ok(service) => service,
                Err(source) => {
                    let listener = UnavailableListener {
                        block,
                        port,
                        source: Arc::new(source),
                    };
                    tracing::warn!("{}", listener.error());
                    Service::new(Caller::Local, ServiceSpec::ListenTunnel { port }, listener)
                }
            },
        }
    }
}

impl Service {
    pub(super) fn dial(creator: Caller, port: NonZeroU16) -> Self {
        Self::new(creator, ServiceSpec::DialTunnel { port }, Dial(port))
    }

    pub(super) fn listen(creator: Caller, port: Option<NonZeroU16>) -> io::Result<Self> {
        let listener = Listen::acquire(port)?;
        let port = listener.port;
        Ok(Self::new(
            creator,
            ServiceSpec::ListenTunnel { port },
            listener,
        ))
    }

    pub(crate) const fn listener_port(&self) -> Option<NonZeroU16> {
        match self.spec {
            ServiceSpec::ListenTunnel { port } => Some(port),
            _ => None,
        }
    }

    pub(crate) const fn restartable_tunnel(&self) -> Option<RestartableTunnel> {
        if !matches!(self.creator, Caller::Local) {
            return None;
        }
        match self.spec {
            ServiceSpec::DialTunnel { port } => Some(RestartableTunnel::Dial { port }),
            ServiceSpec::ListenTunnel { port } => Some(RestartableTunnel::Listen { port }),
            ServiceSpec::Filesystem { .. } | ServiceSpec::External { .. } => None,
        }
    }
}

struct Dial(NonZeroU16);

struct Listen {
    port: NonZeroU16,
    listener: Async<TcpListener>,
}

impl Listen {
    fn acquire(port: Option<NonZeroU16>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port.map_or(0, NonZeroU16::get)))?;
        let port = NonZeroU16::new(listener.local_addr()?.port())
            .ok_or_else(|| io::Error::other("Invalid listening port"))?;
        Ok(Self {
            port,
            listener: Async::new(listener)?,
        })
    }
}

struct UnavailableListener {
    block: BlockId,
    port: NonZeroU16,
    source: Arc<io::Error>,
}

impl UnavailableListener {
    fn error(&self) -> Error {
        Error::ListenerUnavailable {
            block: self.block,
            port: self.port,
            source: Arc::clone(&self.source),
        }
    }
}

impl Provider for UnavailableListener {
    fn call(&self, request: BlockMethod, _context: &CallContext<'_>) -> Result<ServiceReply> {
        endpoint(&request, self.port)
    }

    fn open(
        &self,
        request: BlockStream,
        _stream: &mut Stream,
        _closed: &flume::Receiver<()>,
    ) -> Result<()> {
        if !matches!(request, BlockStream::Accept) {
            return Err(Error::Invalid("stream for provider"));
        }
        Err(self.error())
    }
}

impl Provider for Dial {
    fn call(&self, request: BlockMethod, _context: &CallContext<'_>) -> Result<ServiceReply> {
        endpoint(&request, self.0)
    }

    fn open(
        &self,
        request: BlockStream,
        stream: &mut Stream,
        closed: &flume::Receiver<()>,
    ) -> Result<()> {
        if !matches!(request, BlockStream::Connect) {
            return Err(Error::Invalid("stream for provider"));
        }
        connect(stream, self.0, closed)
    }
}

impl Provider for Listen {
    fn call(&self, request: BlockMethod, _context: &CallContext<'_>) -> Result<ServiceReply> {
        endpoint(&request, self.port)
    }

    fn open(
        &self,
        request: BlockStream,
        stream: &mut Stream,
        closed: &flume::Receiver<()>,
    ) -> Result<()> {
        if !matches!(request, BlockStream::Accept) {
            return Err(Error::Invalid("stream for provider"));
        }
        bridge(stream, closed, async {
            Ok(self.listener.accept().await?.0)
        })
    }
}

const fn endpoint(request: &BlockMethod, port: NonZeroU16) -> Result<ServiceReply> {
    if !matches!(request, BlockMethod::Endpoint) {
        return Err(Error::Invalid("block method for provider"));
    }
    Ok(ServiceReply::Endpoint(TunnelEndpoint { port }))
}

fn connect(stream: &Stream, port: NonZeroU16, closed: &flume::Receiver<()>) -> Result<()> {
    bridge(
        stream,
        closed,
        or(
            async {
                match Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, port.get())).await {
                    Ok(stream) => Ok(stream),
                    Err(_) => Async::<TcpStream>::connect((Ipv6Addr::LOCALHOST, port.get())).await,
                }
            },
            async {
                Timer::after(Duration::from_secs(5)).await;
                Err(io::Error::from(ErrorKind::TimedOut))
            },
        ),
    )
}

fn bridge(
    stream: &Stream,
    closed: &flume::Receiver<()>,
    open: impl Future<Output = io::Result<Async<TcpStream>>>,
) -> Result<()> {
    let client = Async::new(stream.try_clone()?)?;
    let mut ready = Vec::new();
    frame::write_frame(&mut ready, b'r', &[])?;
    block_on(or(
        async {
            let remote = or(open, async {
                client.readable().await?;
                Err(io::Error::from(ErrorKind::ConnectionAborted))
            })
            .await?;
            (&client).write_all(&ready).await?;
            let outgoing = async {
                copy(&client, &remote).await?;
                remote.get_ref().shutdown(Shutdown::Write)
            };
            let incoming = async {
                copy(&remote, &client).await?;
                client.get_ref().shutdown(Shutdown::Write)
            };
            if let Err(error) = try_zip(outgoing, incoming).await {
                tracing::debug!(reason=?error.kind(),"Tunnel closed");
            }
            Ok(())
        },
        async {
            let _closed = closed.recv_async().await;
            Ok::<_, Error>(())
        },
    ))
}
