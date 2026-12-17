use super::{Error, Result};
use kade_protocol::tunnel;
use kade_transport::iroh::{Connection, OPEN_TIMEOUT, RecvStream, SendStream, relay};
use kade_transport::{ExistingSocket, SocketPath};
use std::collections::HashSet;
use std::fs::File;
use std::future::ready;
use std::io::Result as IoResult;
use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use std::path::Path;
use std::time::Duration;
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::{io, time};

pub(super) async fn listen(
    allowed: &HashSet<NonZeroU16>,
    connection: Connection,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let mut bytes = [0; 2];
    time::timeout(Duration::from_secs(5), recv.read_exact(&mut bytes)).await??;
    let Some(port) =
        NonZeroU16::new(u16::from_be_bytes(bytes)).filter(|port| allowed.contains(port))
    else {
        return super::reject(&mut send).await;
    };

    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port.get())).await {
        Ok(listener) => listener,
        Err(error) => {
            super::reject(&mut send).await?;
            return Err(Error::ReversePort(error));
        }
    };

    let result = serve_listener(
        connection,
        &mut send,
        recv,
        &tunnel::reverse_request(port),
        &[],
        || listener.accept(),
    )
    .await;

    drop(listener);
    send.finish()?;
    result
}

pub(super) async fn listen_unix(
    workspace: &Path,
    name: &str,
    request: &[u8],
    connection: Connection,
    mut send: SendStream,
    recv: RecvStream,
) -> Result<()> {
    let socket = match PrivateListener::bind(workspace, name).await {
        Ok(socket) => socket,
        Err(error) => {
            super::reject(&mut send).await?;
            return Err(error);
        }
    };

    let result = serve_listener(connection, &mut send, recv, request, &[], || {
        socket.listener.accept()
    })
    .await;

    drop(socket);
    send.finish()?;
    result
}

struct PrivateListener {
    _path: SocketPath,
    listener: UnixListener,
    _lock: File,
}

impl PrivateListener {
    async fn bind(workspace: &Path, name: &str) -> Result<Self> {
        kade_paths::check_private_directory(workspace)?;
        let lock = kade_paths::lock(&workspace.join(format!("{name}.lock")))
            .map_err(Error::ReverseSocket)?;

        let path = workspace.join(name);
        if let Some(existing) = ExistingSocket::at(&path)? {
            let probe = time::timeout(OPEN_TIMEOUT, UnixStream::connect(&path)).await?;
            existing.reclaim(probe)?;
        }

        let (listener, path) = SocketPath::bind(&path)?;
        Ok(Self {
            _path: path,
            listener: UnixListener::from_std(listener)?,
            _lock: lock,
        })
    }
}

pub(super) async fn serve_listener<S, Address, Accept>(
    connection: Connection,
    send: &mut SendStream,
    mut recv: RecvStream,
    request: &[u8],
    ready_data: &[u8],
    accept: impl Fn() -> Accept,
) -> Result<()>
where
    Accept: Future<Output = IoResult<(S, Address)>> + Send,
    S: io::AsyncRead + io::AsyncWrite + Send + Unpin + 'static,
{
    send.write_all(&[0]).await?;
    send.write_all(ready_data).await?;

    Ok(relay::serve(
        || ready(Ok(connection.clone())),
        request.into(),
        relay::control_end(&mut recv),
        relay::slots(),
        accept,
    )
    .await?)
}
