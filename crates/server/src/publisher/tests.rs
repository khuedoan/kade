mod admission;
mod download;
mod files;
mod forward;
mod relays;
mod sharing;
mod snapshot;
mod transport;
mod workspace;

use crate::admission::PublishedPeer;
use crate::publisher;
use crate::publisher::access;
use crate::publisher::local::OwnerListener;
use anyhow::Result;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use kade_client::Stream;
use kade_client::connection::{Client, ClientPool};
use kade_protocol::api::framing::PUBLISHED_PEER;
use kade_protocol::frame;
use kade_protocol::frame::FRAME_LIMIT;
use kade_protocol::terminal::TERMINAL_SERVICE;
use kade_transport::iroh::service::{Protocol, open_service};
use kade_transport::iroh::{CloseReason, Connection, Device, address, listen, runtime};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use std::{io, thread};
use tokio::io::AsyncRead;
use tokio::task::JoinHandle;
use tokio::{task, time};

pub(super) async fn read_peer(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<[u8; 32]> {
    use tokio::io::AsyncReadExt as _;

    let mut header = [0; frame::HEADER_LEN];
    stream.read_exact(&mut header).await?;
    let (tag, len) = frame::decode_header(header)?;
    assert_eq!(tag, PUBLISHED_PEER);
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await?;
    let peer: PublishedPeer = serde_json::from_slice(&body)?;
    Ok(peer.id)
}

fn client_with_key(target: &EndpointAddr, key: SecretKey) -> Result<Client> {
    let pool = ClientPool::with_device(Arc::new(Device::try_new(key)?));
    Ok(pool.client(&address::ticket(target)?)?)
}

pub(super) struct Publisher {
    host: Endpoint,
    key: SecretKey,
    serving: JoinHandle<()>,
}

impl Publisher {
    pub(super) async fn start(services: publisher::Services) -> Result<Self> {
        Self::with_mode(services, RelayMode::Disabled).await
    }

    async fn with_mode(services: publisher::Services, mode: RelayMode) -> Result<Self> {
        let host = listen(SecretKey::generate(), mode, None).await?;
        let key = SecretKey::generate();
        let access = access::Access::manual([key.public()].into());

        let endpoint = host.clone();
        let serving =
            tokio::spawn(
                async move { publisher::serve_with_access(&endpoint, services, access).await },
            );

        Ok(Self { host, key, serving })
    }

    pub(super) fn client(
        &self,
        run: impl FnOnce(Client) -> Result<()> + Send + 'static,
    ) -> JoinHandle<Result<()>> {
        let addr = self.host.addr();
        let key = self.key.clone();
        task::spawn_blocking(move || run(client_with_key(&addr, key)?))
    }

    pub(super) async fn close(self) -> Result<()> {
        self.host.close().await;
        Ok(self.serving.await?)
    }
}

#[test]
fn paired_devices_share_host_records() -> Result<()> {
    // The device runtimes must outlive the async scenario and drop outside it.
    let first = Arc::new(Device::try_new(SecretKey::generate())?);
    let second = Arc::new(Device::try_new(SecretKey::generate())?);
    let unknown = Arc::new(Device::try_new(SecretKey::generate())?);

    runtime()?.block_on(async {
        let scenario = sharing::run(&first, &second, &unknown);
        time::timeout(Duration::from_secs(30), scenario).await?
    })
}

#[tokio::test]
async fn stopped_input_wakes_only_its_reader() -> Result<()> {
    use anyhow::Context as _;
    use std::io::{Read as _, Write as _};

    let server = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let addr = server.addr();

    let client = task::spawn_blocking(move || -> Result<()> {
        let client = client_with_key(&addr, SecretKey::generate())?;
        let open = || client.open_terminal_with(b"attach", Some(Duration::from_secs(5)));
        let Stream {
            read: mut reader,
            write: mut writer,
        } = open()?;
        let Stream {
            read: mut other,
            write: _writer,
        } = open()?;

        let result = thread::scope(|scope| {
            let read = scope.spawn(|| reader.read(&mut [0]));
            let payload = [33; FRAME_LIMIT];
            assert!((0..128).any(|_| writer.write_all(&payload).is_err()));
            read.join().unwrap()
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);

        let mut delivered = [0; 4];
        other.read_exact(&mut delivered)?;
        assert_eq!(&delivered, b"live");

        Ok(())
    });

    time::timeout(Duration::from_secs(15), async {
        let conn = server.accept().await.context("publisher closed")?.await?;
        let (mut first, mut keys) = conn.accept_bi().await?;
        let mut request = [0; 7];
        keys.read_exact(&mut request).await?;
        assert_eq!(request[0], TERMINAL_SERVICE);
        assert_eq!(&request[1..], b"attach");
        first.write_all(&[0]).await?;

        let (mut second, mut other) = conn.accept_bi().await?;
        other.read_exact(&mut request).await?;
        assert_eq!(request[0], TERMINAL_SERVICE);
        assert_eq!(&request[1..], b"attach");
        keys.stop(1u32.into())?;
        second.write_all(b"\0live").await?;

        client.await??;
        Ok::<_, anyhow::Error>(())
    })
    .await??;

    server.close().await;
    Ok(())
}

#[tokio::test]
async fn direct_panes() -> Result<()> {
    time::timeout(Duration::from_secs(20), transport::run(false)).await?
}

#[tokio::test]
async fn relayed_panes() -> Result<()> {
    time::timeout(Duration::from_secs(30), transport::run(true)).await?
}

#[tokio::test]
async fn unlisted_device_cannot_open_backend() -> Result<()> {
    time::timeout(Duration::from_secs(10), async {
        let dir = tempfile::tempdir()?;
        let listener = OwnerListener::bind(&dir.path().join("tty.sock"))?;
        let ep = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
        let addr = ep.addr();
        let root = dir.path().to_owned();
        let allowed: EndpointId = SecretKey::generate().public();
        let serving =
            tokio::spawn(async move { publisher::serve(&ep, root, [allowed].into()).await });

        let other = Endpoint::bind(presets::Minimal).await?;
        let error = match other.connect(addr, Protocol::Workspace.alpn()).await {
            Ok(conn) => {
                open_service(&Connection::try_from(conn.clone())?, &[TERMINAL_SERVICE])
                    .await
                    .unwrap_err();
                anyhow::Error::new(conn.closed().await)
            }
            Err(err) => anyhow::Error::new(err),
        };

        assert!(
            error
                .chain()
                .any(|cause| cause.to_string().contains("device not allowed")),
            "{error:#}"
        );
        time::timeout(Duration::from_millis(100), listener.accept())
            .await
            .unwrap_err();

        serving.abort();
        other.close().await;
        Ok(())
    })
    .await?
}

#[test]
fn automatic_pairing_reuses_only_a_successful_negotiated_link() -> Result<()> {
    let stranger = Arc::new(Device::try_new(SecretKey::generate())?);
    let device = Arc::new(Device::try_new(SecretKey::generate())?);
    runtime()?.block_on(async {
        time::timeout(
            Duration::from_secs(15),
            pair_and_reconnect(&device, &stranger),
        )
        .await?
    })
}

async fn pair_and_reconnect(device: &Arc<Device>, stranger: &Arc<Device>) -> Result<()> {
    use kade_protocol::shared::Request;
    use std::net::Ipv4Addr;
    use std::num::NonZeroU16;
    use tokio::net::TcpListener;

    let root = tempfile::tempdir()?;
    let server = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let mut access = access::Access::open(HashSet::new(), root.path().join("devices"))?;
    let mode = access::InvitationMode::Automatic;
    let text = address::invitation(&server.addr(), &access.invite(mode)?, mode)?;
    let endpoint = server.clone();
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await?
        .local_addr()?
        .port();
    let port = NonZeroU16::new(port).unwrap();
    let services = publisher::Services {
        reverse: [port].into(),
        ..publisher::Services::new(root.path().to_owned())
    };
    let serving = tokio::spawn(async move {
        publisher::serve_with_access(&endpoint, services, access).await;
    });

    let client = ClientPool::with_device(Arc::clone(device)).client(&text)?;
    let (hosts, forward) = tokio::join!(biased;
        client.shared_async(&Request::Hosts),
        Box::pin(client.reverse_tcp(port, port))
    );
    hosts?;
    drop(forward?);
    let link = client.connection().await?;
    assert_eq!(link.protocol(), Protocol::Pair(mode));

    let replay = ClientPool::with_device(Arc::clone(stranger)).client(&text)?;
    replay.shared_async(&Request::Hosts).await.unwrap_err();

    let denied =
        ClientPool::with_device(Arc::clone(stranger)).client(&address::ticket(&server.addr())?)?;
    denied.shared_async(&Request::Hosts).await.unwrap_err();
    assert!(denied.access_denied());
    denied
        .connection()
        .await
        .expect_err("denied device reconnected");

    link.close(CloseReason::Shutdown);
    assert!(!client.access_denied());
    client.shared_async(&Request::Hosts).await?;
    assert_eq!(client.connection().await?.protocol(), Protocol::Workspace);
    server.close().await;
    serving.await?;
    Ok(())
}
