use crate::publisher;
use anyhow::{Result, ensure};
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, RelayMode, RelayUrl, SecretKey};
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use kade_client::Stream;
use kade_client::connection::ClientPool;
use kade_transport::iroh::{Device, address, listen};
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::{task, time};

pub(super) async fn start_relay() -> Result<(Server, RelayUrl)> {
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new(([127, 0, 0, 1], 0)));
    let relay = Server::spawn(config).await?;
    let url = format!("http://{}", relay.http_addr().unwrap()).parse()?;
    Ok((relay, url))
}

#[tokio::test]
async fn adding_a_host_keeps_the_first_connection_live_on_the_same_relay() -> Result<()> {
    pooled_relay_connections(true).await
}

#[tokio::test]
async fn adding_and_releasing_a_new_relay_preserves_an_existing_shell() -> Result<()> {
    pooled_relay_connections(false).await
}

fn cancel_pending_connection(pool: &ClientPool, device: &Device, relay: &RelayUrl) -> Result<()> {
    let wait_for_route = async |installed| {
        while device.has_relay(relay).await != installed {
            time::sleep(Duration::from_millis(10)).await;
        }
    };

    let unreachable =
        EndpointAddr::new(SecretKey::generate().public()).with_relay_url(relay.clone());
    let pending = pool.client(&address::ticket(&unreachable)?)?;
    let error = pending.verify_terminal(wait_for_route(true)).unwrap_err();
    assert_eq!(error.to_string(), "Connection canceled");
    assert!(device.runtime().block_on(device.has_relay(relay)));

    drop(pending);
    device
        .runtime()
        .block_on(async { time::timeout(Duration::from_secs(3), wait_for_route(false)).await })?;

    Ok(())
}

async fn answer_pings(listener: UnixListener, reply: &'static [u8]) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let (mut connection, _) = listener.accept().await.unwrap();
    super::read_peer(&mut connection).await.unwrap();
    let mut message = [0; 4];
    while connection.read_exact(&mut message).await.is_ok() {
        assert_eq!(&message, b"ping");
        connection.write_all(reply).await.unwrap();
    }
}

async fn pooled_relay_connections(shared_relay: bool) -> Result<()> {
    use std::io::{Read as _, Write as _};

    time::timeout(Duration::from_secs(35), async {
        let root = tempfile::tempdir()?;
        let mut relays = Vec::new();
        let mut urls = Vec::new();
        for _ in 0..if shared_relay { 1 } else { 2 } {
            let (relay, url) = start_relay().await?;
            urls.push(url);
            relays.push(relay);
        }

        let key = SecretKey::generate();
        let mut servers = Vec::new();
        let mut targets = Vec::new();

        for (index, reply) in [b"host one", b"host two"].into_iter().enumerate() {
            let dir = root.path().join(str::from_utf8(reply)?);
            fs::create_dir(&dir)?;
            let listener = UnixListener::bind(dir.join("tty.sock"))?;

            tokio::spawn(answer_pings(listener, reply));

            let relay = urls[index.min(urls.len() - 1)].clone();
            let server = listen(
                SecretKey::generate(),
                RelayMode::custom([relay.clone()]),
                None,
            )
            .await?;
            server.online().await;
            targets.push(address::ticket(
                &EndpointAddr::new(server.id()).with_relay_url(relay),
            )?);

            let endpoint = server.clone();
            let allowed = key.public();
            tokio::spawn(async move { publisher::serve(&endpoint, dir, [allowed].into()).await });
            servers.push(server);
        }

        let endpoint = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .secret_key(key)
            .relay_mode(RelayMode::custom([]))
            .bind()
            .await?;
        task::spawn_blocking(move || -> Result<()> {
            let pool = ClientPool::with_device(Arc::new(Device::with_endpoint(&endpoint)?));
            let first = pool.client(&targets[0])?;
            let device = first.device();
            let Stream {
                read: mut first_rx,
                write: mut first_tx,
            } = first.open_terminal(Some(Duration::from_secs(5)))?;
            let mut reply = [0; 8];
            first_tx.write_all(b"ping")?;
            first_rx.read_exact(&mut reply)?;
            assert_eq!(&reply, b"host one");

            if !shared_relay {
                cancel_pending_connection(&pool, device, &urls[1])?;
            }

            let second = pool.client(&targets[1])?;
            let Stream {
                read: mut second_rx,
                write: mut second_tx,
            } = second.open_terminal(Some(Duration::from_secs(5)))?;
            second_tx.write_all(b"ping")?;
            second_rx.read_exact(&mut reply)?;
            assert_eq!(&reply, b"host two");

            first_tx.write_all(b"ping")?;
            first_rx.read_exact(&mut reply)?;
            assert_eq!(&reply, b"host one");

            drop(second);
            assert!(device.runtime().block_on(device.has_relay(&urls[0])));

            let other = pool.clone();
            pool.close();
            ensure!(
                endpoint.is_closed(),
                "The pool did not close its Iroh endpoint"
            );
            assert!(other.client(&targets[0]).is_err());
            other.close();
            assert!(pool.client(&targets[0]).is_err());

            Ok(())
        })
        .await??;

        for server in servers {
            server.close().await;
        }

        for relay in relays {
            relay.shutdown().await?;
        }

        Ok::<_, anyhow::Error>(())
    })
    .await?
}
