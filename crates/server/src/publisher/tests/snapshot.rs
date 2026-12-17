//! Exercise the blocking catalog client against a local publisher and a private socket.

use super::Publisher;
use crate::publisher;
use anyhow::Result;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, WORKSPACE_CATALOG};
use kade_protocol::frame;
use std::future;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::time;

#[tokio::test]
async fn canceling_a_snapshot_keeps_the_next_workspace_subscription_usable() -> Result<()> {
    time::timeout(Duration::from_secs(15), subscribe()).await?
}

async fn subscribe() -> Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let root = tempfile::tempdir()?;
    let listener = UnixListener::bind(root.path().join("tty.sock"))?;
    let publisher = Publisher::start(publisher::Services::new(root.path().into())).await?;

    let client = publisher.client(|client| {
        let error = client.workspace_snapshot(future::ready(())).unwrap_err();
        assert_eq!(error.to_string(), "Connection canceled");

        let snapshot = client.workspace_snapshot(future::pending())?;
        assert_eq!(snapshot.catalog.version.revision, 7);
        assert_eq!(snapshot.windows, Vec::new());
        Ok(())
    });

    let (mut socket, _) = listener.accept().await?;
    super::read_peer(&mut socket).await?;
    let mut request = [0; frame::HEADER_LEN + WORKSPACE_CATALOG.len()];
    socket.read_exact(&mut request).await?;
    let (operation, payload) = frame::read_frame(&mut request.as_slice())?;
    assert_eq!(operation, CATALOG_SUBSCRIBE);
    assert_eq!(payload, WORKSPACE_CATALOG);

    let mut data = Vec::new();
    frame::write_frame(
        &mut data,
        b'm',
        &serde_json::to_vec(&serde_json::json!({
            "protocol": WORKSPACE_PROTOCOL, "epoch": "1".repeat(32), "revision": 7, "terminals": [], "sessions": [], "windows": [],
            "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
        }))?,
    )?;
    socket.write_all(&data[..3]).await?;
    socket.write_all(&data[3..]).await?;

    client.await??;
    drop(socket);
    publisher.close().await
}
