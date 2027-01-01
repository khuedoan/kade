//! Exercise the same authenticated transport that the desktop uses for edits.

use super::Publisher;
use crate::publisher::Services;
use anyhow::{Result, ensure};
use kade_client::connection::Client;
use kade_client::{Error as ClientError, Stream};
use kade_protocol::api::block::{PaneTarget, TerminalBinding};
use kade_protocol::api::catalog::{CatalogVersion, PlacementReceipt};
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL};
use kade_protocol::api::framing::launch::{LAUNCH_ATTACH, Request};
use kade_protocol::api::framing::{
    CATALOG_SUBSCRIBE, CHECKED_COMMAND, COMMAND, PROBE, WORKSPACE_CATALOG, accept_checked, launch,
};
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::api::server::ServerInfo;
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::{Address, CURSOR, Geometry, Position};
use kade_protocol::{BootId, RequestId, frame};
use kade_transport::iroh::service::Refusal;
use kade_transport::iroh::{CloseReason, Error as TransportError};
use serde_json::json;
use std::num::NonZeroU128;
use std::os::unix::net::UnixStream;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::{task, time};

/// The boot ID of the process in the launch receipt.
const EPOCH: BootId = BootId(NonZeroU128::new(0x0101_0101_0101_0101_0101_0101_0101_0101).unwrap());
const TIMEOUT: Duration = Duration::from_secs(10);

fn launch_request() -> Request {
    let target = PaneTarget::NewWindow {
        id: "a".repeat(32).parse().unwrap(),
        session: None,
        inherit_from: None,
    };
    Request::new(
        EPOCH,
        RequestId::new([7; 16]).unwrap(),
        target,
        None,
        Geometry::INITIAL,
    )
}

fn reply(mut stream: UnixStream, expected: u8) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    let info: ServerInfo = serde_json::from_value(json!({
        "protocol":WORKSPACE_PROTOCOL, "epoch":EPOCH, "host_build":{"version":"test"},
    }))?;

    let (op, data) = frame::read_frame(&mut stream)?;
    assert_eq!(op, expected);
    if op == CATALOG_SUBSCRIBE {
        assert_eq!(data, WORKSPACE_CATALOG);
        let mut catalog = serde_json::to_value(&info)?;
        catalog["revision"] = json!(7);
        catalog["terminals"] = json!([]);
        catalog["sessions"] = json!([]);
        catalog["windows"] = json!([]);
        catalog["split_policy"] = json!("auto_balance");
        catalog["undo_seconds"] = json!(60);
        frame::write_frame(&mut stream, b'm', &serde_json::to_vec(&catalog)?)?;
        return Ok(());
    }

    if op == LAUNCH_ATTACH {
        return terminal(&mut stream, &data);
    }

    let request = if op == PROBE {
        assert_eq!(data, WORKSPACE_PROTOCOL.to_be_bytes());
        frame::write_frame(&mut stream, PROBE, &serde_json::to_vec(&info)?)?;
        let (command, body) = frame::read_frame(&mut stream)?;
        assert_eq!(command, COMMAND);
        serde_json::from_slice(&body)?
    } else {
        accept_checked(&mut stream, &data, EPOCH)?
    };
    ensure!(matches!(
        request,
        ApiRequest::Block(BlockRequest::Rename { .. })
    ));
    frame::write_frame(
        &mut stream,
        b't',
        &serde_json::to_vec(&json!({"epoch":EPOCH,"revision":9}))?,
    )?;
    frame::write_frame(&mut stream, b'x', &[])?;
    Ok(())
}

fn terminal(stream: &mut UnixStream, data: &[u8]) -> Result<()> {
    let checked = launch::decode(data, EPOCH)?;
    let target = checked.create.expect("expected a launch");
    assert_eq!(target.grid, Geometry::INITIAL);
    let tab: WindowView = serde_json::from_value(json!({
        "id":checked.tab,"is_active":true,"focused_block_id":"01".repeat(16),
        "layout":{"name":"Main","blocks":["01".repeat(16)],"tree":{"k":"p","i":0}},
    }))?;
    let version = CatalogVersion {
        epoch: EPOCH,
        revision: 8,
    };
    let cursor = Position::new([8; 16], 0);

    launch::acknowledge(
        stream,
        checked.request_id,
        PlacementReceipt {
            version,
            terminal: TerminalBinding {
                name: checked.pane,
                process: Address::decode(&[1; 48])?,
            },
            destination: tab,
        },
    )?;
    frame::write_frame(stream, CURSOR, &cursor.encode())?;
    frame::write_frame(stream, b'o', b"ready")?;
    assert_eq!(frame::read_frame(stream)?, (b'i', b"working".to_vec()));
    frame::write_frame(stream, b'o', b"working")?;
    Ok(())
}

fn rename(client: &Client, label: &str) -> Result<()> {
    let command = ApiRequest::Block(BlockRequest::Rename {
        terminal: Address::decode(&[1; 48]).unwrap(),
        label: Some(label.into()),
    });
    let version = client
        .workspace_request(&command, Some(EPOCH), Some(TIMEOUT), ProtocolPolicy::Exact)?
        .version()?;
    assert_eq!(version.revision, 9);
    Ok(())
}

#[tokio::test]
async fn only_the_current_authenticated_connection_reuses_workspace_discovery() -> Result<()> {
    let private = tempfile::tempdir()?;
    let workspace = UnixListener::bind(private.path().join("tty.sock"))?;
    let publisher = Publisher::start(Services::new(private.path().into())).await?;
    let client = publisher.client(|client| {
        let request = launch_request();
        rename(&client, "First")?;
        rename(&client, "Warm")?;

        {
            let (
                receipt,
                Stream {
                    mut read,
                    mut write,
                },
            ) = client.open_launch(&request)?;
            assert_eq!(receipt.position.0.stream().0, [8; 16]);
            assert_eq!(frame::read_frame(&mut read)?, (b'o', b"ready".to_vec()));
            frame::write_frame(&mut write, b'i', b"working")?;
            assert_eq!(frame::read_frame(&mut read)?, (b'o', b"working".to_vec()));
        }

        let old = client.device().runtime().block_on(client.connection())?;
        old.close(CloseReason::Shutdown);
        rename(&client, "Reconnected")?;
        Ok(())
    });

    for expected in [PROBE, CHECKED_COMMAND, LAUNCH_ATTACH, PROBE] {
        let (mut stream, _) = time::timeout(TIMEOUT, workspace.accept()).await??;
        assert_eq!(
            super::read_peer(&mut stream).await?,
            *publisher.key.public().as_bytes()
        );
        let stream = stream.into_std()?;
        task::spawn_blocking(move || reply(stream, expected)).await??;
    }
    time::timeout(TIMEOUT, client).await???;
    publisher.close().await
}

#[tokio::test]
async fn a_refused_service_is_distinct_from_a_lost_launch_reply() -> Result<()> {
    for forwarded in [false, true] {
        let private = tempfile::tempdir()?;
        let workspace = UnixListener::bind(private.path().join("tty.sock"))?;
        let publisher = Publisher::start(Services::new(private.path().into())).await?;
        let client = publisher.client(move |client| {
            rename(&client, "Discover")?;
            let request = launch_request();
            let Err(error) = client.open_launch(&request) else {
                panic!("accepted a launch without a receipt");
            };
            assert!(
                matches!(
                    (forwarded, &error),
                    (true, ClientError::Unconfirmed(_))
                        | (
                            false,
                            ClientError::Transport(TransportError::Refused(Refusal::Unavailable))
                        )
                ),
                "{error:#}"
            );
            Ok(())
        });

        let (mut stream, _) = time::timeout(TIMEOUT, workspace.accept()).await??;
        assert_eq!(
            super::read_peer(&mut stream).await?,
            *publisher.key.public().as_bytes()
        );
        let stream = stream.into_std()?;
        let active = forwarded.then_some(workspace);
        task::spawn_blocking(move || reply(stream, PROBE)).await??;

        if let Some(active) = active {
            let (mut stream, _) = time::timeout(TIMEOUT, active.accept()).await??;
            assert_eq!(
                super::read_peer(&mut stream).await?,
                *publisher.key.public().as_bytes()
            );
            let mut stream = stream.into_std()?;
            task::spawn_blocking(move || -> Result<()> {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(TIMEOUT))?;
                assert_eq!(frame::read_frame(&mut stream)?.0, LAUNCH_ATTACH);
                Ok(())
            })
            .await??;
        }

        time::timeout(TIMEOUT, client).await???;
        publisher.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_catalog_primes_the_first_launch_only_on_its_own_connection() -> Result<()> {
    let private = tempfile::tempdir()?;
    let workspace = UnixListener::bind(private.path().join("tty.sock"))?;
    let publisher = Publisher::start(Services::new(private.path().into())).await?;
    let client = publisher.client(|client| {
        let feed = client.subscribe_catalog(ProtocolPolicy::Exact, Some(TIMEOUT), || false)?;
        assert_eq!(feed.first.catalog.version.revision, 7);

        let request = launch_request();
        let (
            receipt,
            Stream {
                mut read,
                mut write,
            },
        ) = client.open_launch(&request)?;
        assert_eq!(
            receipt.placement.version.epoch,
            feed.first.catalog.version.epoch
        );
        assert!(receipt.placement.version.revision > feed.first.catalog.version.revision);
        assert_eq!(frame::read_frame(&mut read)?, (b'o', b"ready".to_vec()));
        frame::write_frame(&mut write, b'i', b"working")?;
        assert_eq!(frame::read_frame(&mut read)?, (b'o', b"working".to_vec()));
        rename(&client, "Current")?;

        let old = client.device().runtime().block_on(client.connection())?;
        old.close(CloseReason::Shutdown);
        rename(&client, "Replacement")?;
        Ok(())
    });

    let (mut feed, _) = time::timeout(TIMEOUT, workspace.accept()).await??;
    assert_eq!(
        super::read_peer(&mut feed).await?,
        *publisher.key.public().as_bytes()
    );
    let feed = feed.into_std()?;
    let metadata = feed.try_clone()?;
    task::spawn_blocking(move || reply(metadata, CATALOG_SUBSCRIBE)).await??;

    for expected in [LAUNCH_ATTACH, CHECKED_COMMAND, PROBE] {
        let (mut stream, _) = time::timeout(TIMEOUT, workspace.accept()).await??;
        assert_eq!(
            super::read_peer(&mut stream).await?,
            *publisher.key.public().as_bytes()
        );
        let stream = stream.into_std()?;
        task::spawn_blocking(move || reply(stream, expected)).await??;
    }
    time::timeout(TIMEOUT, client).await???;
    drop(feed);
    publisher.close().await
}

#[tokio::test]
async fn file_watches_share_one_authenticated_workspace_stream() -> Result<()> {
    use crate::Server;
    use crate::blocks::ProviderRegistry;
    use kade_client::host::Host;
    use kade_config::Config;
    use std::fs;
    use std::sync::Arc;

    let private = tempfile::tempdir()?;
    let socket = private.path().join("tty.sock");
    let workspace = UnixListener::bind(&socket)?;
    let server = Arc::new(Server::new(
        socket,
        Config::default(),
        None,
        ProviderRegistry::default(),
        Arc::default(),
    ));
    let publisher = Publisher::start(Services::new(private.path().into())).await?;
    let first = private.path().join("first.md");
    let second = private.path().join("second.md");
    fs::write(&first, "first")?;
    fs::write(&second, "second")?;
    let client = publisher.client(move |client| {
        let host = Host::remote(Arc::new(client));
        let first_watch = host.watch_file(first.to_str().unwrap().into());
        let second_watch = host.watch_file(second.to_str().unwrap().into());
        let runtime = host.remote_client().unwrap().device().runtime();
        runtime.block_on(async {
            time::timeout(TIMEOUT, first_watch.changes().recv()).await??;
            time::timeout(TIMEOUT, second_watch.changes().recv()).await??;
            fs::write(first, "edited")?;
            time::timeout(TIMEOUT, first_watch.changes().recv()).await??;
            assert!(second_watch.changes().is_empty());
            drop(first_watch);
            fs::write(second, "edited")?;
            time::timeout(TIMEOUT, second_watch.changes().recv()).await??;
            Ok(())
        })
    });
    let (stream, _) = time::timeout(TIMEOUT, workspace.accept()).await??;
    let mut stream = stream.into_std()?;
    stream.set_nonblocking(false)?;
    let serving = task::spawn_blocking(move || server.handle_connection(&mut stream));
    time::timeout(TIMEOUT, client).await???;
    time::timeout(TIMEOUT, serving).await??;
    publisher.close().await
}
