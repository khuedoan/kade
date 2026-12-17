use super::{link_failure, reconnect};
use crate::connection::Client;
use crate::{Error, Result};
use kade_protocol::tunnel::{Bind, Destination, Endpoint};
use kade_transport::iroh::service::open_service;
use kade_transport::iroh::{Connection, OPEN_TIMEOUT, relay};
use kade_transport::{ForwardSocket, SocketPath};
use std::future::ready;
use std::num::NonZeroU16;
use std::sync::Arc;
use tokio::net::{TcpListener, UnixListener};
use tokio::time;

/// A local listener that keeps its address across publisher connections.
pub struct LocalForward {
    listener: Listener,
    connection: Connection,
    destination: Destination,
}

enum Listener {
    Tcp(TcpListener),
    Unix(UnixListener, SocketPath),
}

impl Client {
    /// Check the host grant and bind the local listener. The destination can start later.
    ///
    /// # Errors
    /// Fails if the publisher denies the destination or the listener cannot bind.
    pub async fn forward_endpoint(
        &self,
        bind: Bind,
        destination: Destination,
    ) -> Result<(Bind, LocalForward)> {
        let connection = check_destination(self, &destination).await?;

        let (bound, listener) = match bind {
            Endpoint::Tcp(tcp) => {
                let listener = TcpListener::bind(tcp.address()).await?;
                let port =
                    NonZeroU16::new(listener.local_addr()?.port()).ok_or(Error::ForwardPort)?;
                (Endpoint::Tcp(tcp.with_port(port)), Listener::Tcp(listener))
            }
            Endpoint::Unix(path) => {
                let (listener, guard) = ForwardSocket::try_new(path.as_path())?.bind()?;
                let listener = UnixListener::from_std(listener)?;
                (Endpoint::Unix(path), Listener::Unix(listener, guard))
            }
        };

        Ok((
            bound,
            LocalForward {
                listener,
                connection,
                destination,
            },
        ))
    }
}

impl LocalForward {
    /// Serve local connections until stopped. Check the grant again after a disconnect.
    ///
    /// # Errors
    /// Fails if the listener fails or the host no longer grants the destination.
    pub async fn wait_until(
        self,
        client: &Client,
        stopping: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        let Self {
            listener,
            mut connection,
            destination,
        } = self;
        let request: Arc<[u8]> = destination.dial_request().into();
        let serve = async {
            loop {
                let stop = async {
                    connection.closed().await;
                    Err(link_failure(&connection, Error::ForwardDisconnected))
                };
                let dial = || ready(Ok(connection.clone()));
                let slots = relay::slots();
                let request = Arc::clone(&request);
                let result = match &listener {
                    Listener::Tcp(listener) => {
                        relay::serve(dial, request, stop, slots, || listener.accept()).await
                    }
                    Listener::Unix(listener, _path) => {
                        relay::serve(dial, request, stop, slots, || listener.accept()).await
                    }
                };
                match result {
                    Err(Error::ForwardDisconnected) => {
                        connection = reconnect(|| check_destination(client, &destination)).await?;
                    }
                    result => return result,
                }
            }
        };

        tokio::select! {
            biased;
            result = stopping => result,
            result = serve => result,
        }
    }
}

async fn check_destination(client: &Client, destination: &Destination) -> Result<Connection> {
    time::timeout(OPEN_TIMEOUT, async {
        let connection = client.connection().await?;
        let check = async {
            let (mut send, mut recv) =
                open_service(&connection, &destination.check_request()).await?;
            send.finish()?;
            recv.expect_end().await?;
            Ok::<_, Error>(())
        };
        check
            .await
            .map_err(|error| link_failure(&connection, error))?;
        Ok(connection)
    })
    .await
    .map_err(|source| Error::Timeout("Checking the forward destination timed out", source))?
}
