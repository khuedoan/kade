//! Forward local and remote sockets over an authenticated connection.

mod local;
mod reverse;
mod unix;

use crate::connection::Client;
use crate::{Error, Result};
use kade_protocol::tunnel::Target;
use kade_transport::iroh::service::Refusal;
use kade_transport::iroh::{Connection, ConnectionState, Error as TransportError, relay};
pub use local::LocalForward;
pub use reverse::{RemoteForward, ReverseForward};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread;
use tokio::net::TcpListener as AsyncTcpListener;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::{self, Duration, Instant};
pub use unix::UnixForward;

/// A local IPv4 loopback listener. Dropping the handle requests shutdown.
pub struct TcpForward {
    address: SocketAddr,
    task: ForwardTask,
    slots: Arc<Semaphore>,
}

impl TcpForward {
    /// The bound address, including the port selected by the OS.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// Whether the listener still accepts a shutdown request.
    #[must_use]
    pub fn listening(&self) -> bool {
        !self.task.stop.is_closed()
    }

    /// Whether a connection occupies a forwarding slot.
    #[must_use]
    pub fn in_use(&self) -> bool {
        self.slots.available_permits() < relay::CONNECTION_LIMIT
    }

    /// Run until the listener exits or the stop signal arrives. Wait for the listener to close.
    ///
    /// # Errors
    /// Returns a listener or stop signal error.
    pub async fn wait_until(self, stopping: impl Future<Output = Result<()>>) -> Result<()> {
        self.task.wait_until(stopping).await
    }
}

struct ForwardTask {
    stop: oneshot::Sender<()>,
    done: oneshot::Receiver<Result<()>>,
}

impl ForwardTask {
    async fn wait_until(mut self, stopping: impl Future<Output = Result<()>>) -> Result<()> {
        tokio::select! {
            result = &mut self.done => result?,
            result = stopping => {
                drop(self.stop);
                (&mut self.done).await??;
                result
            }
        }
    }
}

fn dial(peer: &Arc<Client>) -> impl Future<Output = Result<Connection>> + use<> {
    let peer = Arc::clone(peer);
    async move { peer.connection().await }
}

impl Client {
    /// Forward local loopback connections to the target on the host. Use port zero to request
    /// an available port.
    ///
    /// # Errors
    /// Fails if the listener cannot bind or the forwarding task cannot start.
    pub fn forward(self: &Arc<Self>, target: &Target, local_port: u16) -> Result<TcpForward> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local_port))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;

        let slots = relay::slots();
        let available = Arc::clone(&slots);
        let task = self.start_forward(target, async move |peer, request, stopping| {
            let listener = AsyncTcpListener::from_std(listener)?;
            relay::serve(
                || dial(&peer),
                request,
                stopped(stopping),
                available,
                || listener.accept(),
            )
            .await
        })?;

        Ok(TcpForward {
            address,
            task,
            slots,
        })
    }

    fn start_forward(
        self: &Arc<Self>,
        target: &Target,
        run: impl AsyncFnOnce(Arc<Self>, Arc<[u8]>, oneshot::Receiver<()>) -> Result<()>
        + Send
        + 'static,
    ) -> Result<ForwardTask> {
        let (stop, stopping) = oneshot::channel();
        let (record, done) = oneshot::channel();
        let client = Arc::clone(self);
        let request = target.request().into();

        thread::Builder::new()
            .name("kade-forward".into())
            .spawn(move || {
                let result =
                    client
                        .device()
                        .runtime()
                        .block_on(run(Arc::clone(&client), request, stopping));

                if let Err(Err(error)) = record.send(result) {
                    tracing::debug!(
                        disconnected = error.disconnected(),
                        "Forward closed after its handle was dropped"
                    );
                }
            })?;

        Ok(ForwardTask { stop, done })
    }
}

async fn stopped(stopping: oneshot::Receiver<()>) -> Result<()> {
    stopping.await.or(Ok(()))
}

fn link_failure(connection: &Connection, error: Error) -> Error {
    match connection.state() {
        ConnectionState::Open => error,
        ConnectionState::Denied => Error::Denied,
        ConnectionState::Disconnected => match error {
            Error::Transport(TransportError::Refused(Refusal::Unavailable))
            | Error::ForwardAddressInUse
            | Error::ForwardPort
            | Error::UnexpectedReply => error,
            _ => Error::ForwardDisconnected,
        },
    }
}

async fn reconnect<T, Attempt>(mut open: impl FnMut() -> Attempt) -> Result<T>
where
    Attempt: Future<Output = Result<T>>,
{
    let mut delay = Duration::from_millis(100);
    let mut occupied_since = None;
    loop {
        match open().await {
            Err(Error::ForwardAddressInUse)
                if occupied_since.get_or_insert_with(Instant::now).elapsed()
                    < Duration::from_secs(5) => {}
            Err(
                Error::ForwardDisconnected
                | Error::Timeout(..)
                | Error::Transport(
                    TransportError::Connect(_)
                    | TransportError::Timeout(_)
                    | TransportError::Refused(Refusal::Busy),
                ),
            ) => {}
            result => return result,
        }
        time::sleep(delay).await;
        delay = (2 * delay).min(Duration::from_secs(2));
    }
}
