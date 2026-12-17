use super::ForwardTask;
use crate::Result;
use crate::connection::Client;
use kade_protocol::tunnel::Target;
use kade_transport::SocketPath;
use kade_transport::iroh::relay;
use std::path::Path;
use std::sync::Arc;
use tokio::net::UnixListener;

/// A local Unix socket listener. Dropping the handle requests shutdown.
pub struct UnixForward(ForwardTask);

impl UnixForward {
    /// Run until the listener exits or the stop signal arrives. Wait for the listener to close.
    ///
    /// # Errors
    /// Returns a listener or stop signal error.
    pub async fn wait_until(self, stopping: impl Future<Output = Result<()>>) -> Result<()> {
        self.0.wait_until(stopping).await
    }
}

impl Client {
    /// Forward connections from a local Unix socket to the target on the host.
    ///
    /// # Errors
    /// Fails if the socket cannot bind or the forwarding task cannot start.
    pub fn forward_unix(self: &Arc<Self>, target: &Target, path: &Path) -> Result<UnixForward> {
        let (listener, socket) = SocketPath::bind(path)?;

        let task = self.start_forward(target, async move |peer, request, stopping| {
            let _socket = socket;
            let listener = UnixListener::from_std(listener)?;

            relay::serve(
                || super::dial(&peer),
                request,
                super::stopped(stopping),
                relay::slots(),
                || listener.accept(),
            )
            .await
        })?;

        Ok(UnixForward(task))
    }
}
