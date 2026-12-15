//! Accept local connections for both directions of an Iroh forward.

use super::service::open_service;
use super::{Connection, Error as TransportError, OPEN_TIMEOUT, RecvStream, Result, SendStream};
use std::io::{Error, Result as IoResult};
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinError, JoinSet};
use tokio::{io, time};

/// Bound simultaneous streams on one connection or listener.
pub const CONNECTION_LIMIT: usize = 32;
pub(super) const AT_CAPACITY: u32 = 2;

/// Create one independent set of stream permits.
#[must_use]
pub fn slots() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(CONNECTION_LIMIT))
}

/// Reserve a stream slot. Refuse both directions if all slots are in use.
#[must_use]
pub fn admit(
    slots: &Arc<Semaphore>,
    (mut send, mut recv): (SendStream, RecvStream),
) -> Option<(OwnedSemaphorePermit, SendStream, RecvStream)> {
    let Ok(slot) = Arc::clone(slots).try_acquire_owned() else {
        recv.stop(AT_CAPACITY);
        send.reset(AT_CAPACITY);
        return None;
    };

    Some((slot, send, recv))
}

/// Forward connections from a local listener. Each accepted stream uses a fresh
/// call to the dialer, so a client can reconnect while a reverse listener stays pinned.
///
/// # Errors
/// Fails when the listener fails or the control stream returns an error.
pub async fn serve<S, Address, Accept, Dial, E>(
    connect: impl Fn() -> Dial,
    request: Arc<[u8]>,
    stopping: impl Future<Output = Result<(), E>>,
    slots: Arc<Semaphore>,
    accept: impl Fn() -> Accept,
) -> Result<(), E>
where
    E: From<TransportError> + From<Error> + Send + 'static,
    Dial: Future<Output = Result<Connection, E>> + Send + 'static,
    Accept: Future<Output = IoResult<(S, Address)>> + Send,
    S: io::AsyncRead + io::AsyncWrite + Unpin + Send + 'static,
{
    tokio::pin!(stopping);
    let mut connections = JoinSet::new();

    let result = loop {
        tokio::select! {
            result = &mut stopping => break result,
            accepted = accept() => {
                let local = match accepted {
                    Ok((connection, _)) => connection,
                    Err(error) => {
                        let Some(delay) = crate::accept_retry(&error) else { break Err(error.into()) };
                        tokio::select! {
                            result = &mut stopping => break result,
                            () = time::sleep(delay) => continue,
                        }
                    }
                };
                let Ok(permit) = Arc::clone(&slots).try_acquire_owned() else { continue };

                let link = connect();
                let request = Arc::clone(&request);
                connections.spawn(async move {
                    let _permit = permit;
                    let (send, recv) = time::timeout(OPEN_TIMEOUT, async {
                        open_service(&link.await?, &request).await.map_err(E::from)
                    }).await.map_err(TransportError::Timeout)??;

                    bridge(send, recv, local).await.map_err(E::from)
                });
            }
            Some(result) = connections.join_next(), if !connections.is_empty() => report(result),
        }
    };

    connections.shutdown().await;
    result
}

fn report<E>(result: Result<Result<(), E>, JoinError>) {
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) => tracing::debug!("Forward stream closed"),
        Err(error) => tracing::warn!(panicked = error.is_panic(), "Forward task failed"),
    }
}

/// Relay both directions until the local or remote service closes.
///
/// # Errors
/// Fails if either side cannot forward data.
pub async fn bridge(
    send: SendStream,
    recv: RecvStream,
    mut local: impl io::AsyncRead + io::AsyncWrite + Unpin,
) -> IoResult<()> {
    io::copy_bidirectional(&mut local, &mut io::join(recv.0, send.0)).await?;
    Ok(())
}

/// A reverse listener stays alive until its control stream ends.
///
/// # Errors
/// Rejects control data or a broken stream.
pub async fn control_end(recv: &mut RecvStream) -> Result<()> {
    if recv.0.read(&mut [0]).await?.is_some() {
        return Err(TransportError::UnexpectedControl);
    }
    Ok(())
}
