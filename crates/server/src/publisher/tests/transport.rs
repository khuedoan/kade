//! Exercise all services on the same connection, with and without a relay.

use super::{Publisher, relays};
use crate::publisher;
use anyhow::{Result, ensure};
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode};
use kade_client::connection::{Client, ClientPool};
use kade_protocol::filesystem::{
    CopyAttributes, CopyLinks, CopyPermissions, DOWNLOAD_CHECK_SERVICE, DOWNLOAD_SERVICE,
    DownloadHeader, DownloadMode, MAX_MEDIA_PREVIEW_BYTES, MAX_RECEIPT, PREVIEW_SERVICE,
    UPLOAD_SERVICE,
};
use kade_protocol::terminal::TERMINAL_SERVICE;
use kade_protocol::tunnel::{SOCKET_SERVICE, TCP_SERVICE, Target};
use kade_transport::iroh::service::open_service;
use kade_transport::iroh::{Connection, Device, PathKind, RecvStream, SendStream, address, relay};
use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, future, io};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::{task, time};

async fn terminal_backend(listener: UnixListener) -> Result<()> {
    let mut workers = JoinSet::new();

    for index in 0..=relay::CONNECTION_LIMIT {
        let (mut stream, _) = listener.accept().await?;
        super::read_peer(&mut stream).await?;
        workers.spawn(async move {
            let mut input = Vec::new();
            stream.read_to_end(&mut input).await?;
            ensure!(
                input == format!("pane input {index}").as_bytes(),
                "Wrong pane request"
            );

            stream
                .write_all(format!("terminal output {index}").as_bytes())
                .await?;
            Ok::<_, anyhow::Error>(())
        });
    }

    while let Some(worker) = workers.join_next().await {
        worker??;
    }

    Ok(())
}

fn previews(client: &Client, preview_dir: &Path) -> Result<()> {
    let preview = |path: &str| client.preview_file(path, |_, _| {}, future::pending());
    let text = preview_dir.join("notes with spaces.txt");
    let content = "Notes from the host. 界 e\u{301}\n";
    fs::write(&text, content)?;
    let text = text.to_str().unwrap();
    assert_eq!(preview(text)?, content.as_bytes());

    let payload = vec![b'x'; 512 * 1024];
    fs::write(text, &payload)?;
    let (tx, rx) = oneshot::channel();
    let mut cancel = Some(tx);
    let mut last = 0;

    let canceled = client.preview_file(
        text,
        |done, size| {
            assert_eq!(size, u64::try_from(payload.len()).unwrap());
            assert!(done > last);
            last = done;

            if let Some(tx) = cancel.take() {
                tx.send(()).unwrap();
            }
        },
        async { rx.await.unwrap() },
    );

    assert_eq!(canceled.unwrap_err().to_string(), "Preview canceled");
    assert!(last > 0 && last < u64::try_from(payload.len()).unwrap());
    assert_eq!(preview(text)?, payload);

    fs::write(text, vec![b'x'; MAX_MEDIA_PREVIEW_BYTES + 1])?;
    let error = preview(text).unwrap_err();
    assert_eq!(error.to_string(), "The file is too large to preview");
    preview("relative.txt").unwrap_err();

    Ok(())
}

async fn upload(conn: &Connection, name: &[u8], len: u64, data: &[u8]) -> Result<Vec<u8>> {
    let (mut upload, mut receipt) = open_service(conn, &[UPLOAD_SERVICE]).await?;
    upload.write_all(&[0, 1, 0]).await?;
    upload
        .write_all(&u16::try_from(name.len())?.to_be_bytes())
        .await?;
    upload.write_all(&len.to_be_bytes()).await?;
    upload.write_all(name).await?;
    let mut status = [0];
    receipt.read_exact(&mut status).await?;
    if status == [0] {
        upload.write_all(data).await?;
        upload.finish()?;
        receipt.read_exact(&mut status).await?;
        if status == [0] {
            receipt.read_exact(&mut status).await?;
        }
    }

    let mut response = status.to_vec();
    response.extend(receipt.read_bounded(4096).await?);
    Ok(response)
}

async fn download(conn: &Connection, source: &Path, limit: usize) -> Result<Vec<u8>> {
    let (mut request, mut download) = open_service(conn, &[PREVIEW_SERVICE]).await?;
    let path = source.to_str().unwrap().as_bytes();
    request
        .write_all(&u16::try_from(path.len())?.to_be_bytes())
        .await?;
    request.write_all(path).await?;
    request.finish()?;

    Ok(download.read_bounded(limit).await?)
}

async fn files_round_trip(conn: &Connection, root: &Path) -> Result<()> {
    let old_download = open_service(conn, &[20]).await.unwrap_err();
    assert_eq!(
        old_download.to_string(),
        "Host could not open the requested service"
    );
    for service in [UPLOAD_SERVICE, DOWNLOAD_SERVICE] {
        let (request, response) = open_service(conn, &[service]).await?;
        drop(response);
        assert!(!time::timeout(Duration::from_secs(5), request.acknowledged()).await??);
    }
    let name = b"sample data.bin";
    let data = [0, 128, 255, 13, 10].repeat(4096);
    let len = u64::try_from(data.len())?;

    let response = upload(conn, name, len, &data).await?;
    assert_eq!(response.first(), Some(&0));
    let length = usize::from(u16::from_be_bytes(response[1..3].try_into()?));
    assert_eq!(length, response.len() - 3);
    let destination = Path::new(str::from_utf8(&response[3..])?);
    assert!(destination.starts_with(root));
    assert_eq!(destination.file_name().unwrap(), "sample data.bin");
    assert_eq!(fs::read(destination)?, data);

    let result = download(conn, destination, data.len() + 9).await?;
    assert_eq!(result[0], 0);
    assert_eq!(u64::from_be_bytes(result[1..9].try_into()?), len);
    assert_eq!(&result[9..], data);

    assert_eq!(download(conn, root, 4096).await?.first(), Some(&1));
    assert_eq!(upload(conn, b"../", 0, b"").await?.first(), Some(&1));
    assert_eq!(upload(conn, b"part", 9, b"short").await?.first(), Some(&1));
    assert_eq!(super::files::upload_entries(root)?.len(), 2);

    Ok(())
}

async fn download_checks(conn: &Connection) -> Result<()> {
    let (request, response) = open_service(conn, &[DOWNLOAD_CHECK_SERVICE]).await?;
    drop(response);
    assert!(!time::timeout(Duration::from_secs(5), request.acknowledged()).await??);

    let source = tempfile::tempdir()?;
    let root = source.path().canonicalize()?;
    let file = root.join("file");
    fs::write(&file, b"file payload")?;
    symlink("file", root.join("link"))?;

    let check = async |path: &Path, recursive, mode, trailing: &[u8]| {
        let (mut send, mut recv) = open_service(conn, &[DOWNLOAD_CHECK_SERVICE]).await?;
        let path = path.to_str().unwrap().as_bytes();
        let header = DownloadHeader {
            path_len: path.len(),
            recursive,
            mode,
        };
        let mut request = header.encode()?.to_vec();
        request.extend(path);
        request.extend(trailing);
        send.write_all(&request).await?;
        send.finish()?;
        Ok::<_, anyhow::Error>(recv.read_bounded(MAX_RECEIPT).await?)
    };
    let copy = DownloadMode::Copy(CopyAttributes::default());
    let reply = |size: u64| [[0].as_slice(), &size.to_be_bytes()].concat();
    assert_eq!(
        check(&file, false, DownloadMode::Checked, b"").await?,
        reply(12)
    );
    assert_eq!(check(&file, false, copy, b"").await?, reply(12));
    assert_eq!(check(&root, true, copy, b"").await?, reply(2560));
    let response = check(&root, false, copy, b"").await?;
    assert_eq!(response.first(), Some(&1));
    assert!(str::from_utf8(&response[1..])?.contains("recursive mode"));
    assert_eq!(
        check(&file, false, DownloadMode::Read, b"").await?.first(),
        Some(&1)
    );
    assert_eq!(check(&file, false, copy, b"extra").await?.first(), Some(&1));

    fs::remove_file(root.join("link"))?;
    symlink("../outside", root.join("link"))?;
    let denied = check(&root, true, copy, b"").await?;
    assert_eq!(denied.first(), Some(&1));
    let message = str::from_utf8(&denied[1..])?;
    assert!(message.contains("link"), "{message}");
    assert!(message.contains("--allow-external-links"), "{message}");
    let allow = DownloadMode::Copy(CopyAttributes {
        permissions: CopyPermissions::PreserveMode,
        links: CopyLinks::AllowExternal,
    });
    assert_eq!(check(&root, true, allow, b"").await?, reply(3072));
    Ok(())
}

#[tokio::test]
async fn download_check_protocol() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(workspace.path().into())).await?;
    let result = publisher
        .client(|client| {
            client.device().runtime().block_on(async {
                let conn = client.connection().await?;
                time::timeout(Duration::from_secs(10), download_checks(&conn)).await?
            })
        })
        .await;
    publisher.close().await?;
    result?
}

async fn terminals(conn: &Connection) -> Result<()> {
    let (mut obsolete, mut response) = conn.open_stream().await?;
    obsolete.write_all(&[3]).await?;
    assert_eq!(
        response.read_bounded(1).await?,
        [1],
        "Retired service must be refused"
    );

    let mut active = Vec::new();
    for index in 0..relay::CONNECTION_LIMIT {
        active.push((index, open_service(conn, &[TERMINAL_SERVICE]).await?));
    }

    let error = open_service(conn, &[TERMINAL_SERVICE]).await.unwrap_err();
    assert_eq!(error.to_string(), "The host has reached its stream limit");

    for (index, stream) in active.into_iter().rev() {
        exchange(index, stream).await?;
    }

    exchange(
        relay::CONNECTION_LIMIT,
        open_service(conn, &[TERMINAL_SERVICE]).await?,
    )
    .await
}

async fn exchange(index: usize, (mut input, mut output): (SendStream, RecvStream)) -> Result<()> {
    input
        .write_all(format!("pane input {index}").as_bytes())
        .await?;
    input.finish()?;

    assert_eq!(
        output.read_bounded(64).await?,
        format!("terminal output {index}").as_bytes()
    );
    Ok(())
}

async fn forward<S: AsyncRead + AsyncWrite + Unpin, A>(
    conn: &Connection,
    service: &[u8],
    accept: impl Future<Output = io::Result<(S, A)>>,
    request: &[u8],
    reply: &[u8],
) -> Result<()> {
    let (mut send, mut recv) = open_service(conn, service).await?;
    let (mut backend, _) = accept.await?;

    send.write_all(request).await?;
    send.finish()?;
    let mut received = Vec::new();
    backend.read_to_end(&mut received).await?;
    assert_eq!(received, request);

    backend.write_all(reply).await?;
    backend.shutdown().await?;
    assert_eq!(recv.read_bounded(64).await?, reply);

    Ok(())
}

async fn forwarding(
    conn: &Connection,
    tcp: &TcpListener,
    socket: &UnixListener,
    dir: &Path,
) -> Result<()> {
    let unlisted = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let hidden_socket = UnixListener::bind(dir.join("hidden.sock"))?;

    let [high, low] = unlisted.local_addr()?.port().to_be_bytes();
    open_service(conn, &[TCP_SERVICE, high, low])
        .await
        .unwrap_err();
    time::timeout(Duration::from_millis(100), unlisted.accept())
        .await
        .unwrap_err();

    let [high, low] = tcp.local_addr()?.port().to_be_bytes();
    forward(
        conn,
        &[TCP_SERVICE, high, low],
        tcp.accept(),
        b"local request",
        b"host reply",
    )
    .await?;

    let unlisted_socket: Target = "hidden".parse()?;
    for request in [unlisted_socket.request(), vec![SOCKET_SERVICE, u8::MAX]] {
        open_service(conn, &request).await.unwrap_err();
    }

    time::timeout(Duration::from_millis(100), hidden_socket.accept())
        .await
        .unwrap_err();

    let target: Target = "reports".parse()?;
    forward(
        conn,
        &target.request(),
        socket.accept(),
        b"reports request",
        b"reports reply",
    )
    .await
}

pub(super) async fn run(relay_only: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let terminal = UnixListener::bind(root.path().join("tty.sock"))?;
    let tty = tokio::spawn(terminal_backend(terminal));

    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let allowed_port = NonZeroU16::new(tcp.local_addr()?.port()).unwrap();
    let socket_dir = tempfile::tempdir()?;
    let socket_path = socket_dir.path().join("reports.sock");
    let socket = UnixListener::bind(&socket_path)?;

    let (mode, relay) = if relay_only {
        let (relay, url) = relays::start_relay().await?;
        (RelayMode::custom([url]), Some(relay))
    } else {
        (RelayMode::Disabled, None)
    };

    let services = publisher::Services {
        forward: [allowed_port].into(),
        sockets: [("reports".parse()?, socket_path)].into(),
        ..publisher::Services::new(root.path().into())
    };
    let publisher = Publisher::with_mode(services, mode.clone()).await?;
    if relay_only {
        publisher.host.online().await;
    }

    let route = address::ticket(&publisher.host.addr())?;
    let mut builder = Endpoint::builder(presets::Minimal)
        .secret_key(publisher.key.clone())
        .relay_mode(mode);
    if relay_only {
        builder = builder.clear_ip_transports();
    }
    let endpoint = builder.bind().await?;
    task::spawn_blocking(move || -> Result<()> {
        let pool = ClientPool::with_device(Arc::new(Device::with_endpoint(&endpoint)?));
        let client = pool.client(&route)?;
        let runtime = client.device().runtime();
        let conn = runtime.block_on(async {
            let conn = client.connection().await?;
            let path = if relay_only {
                PathKind::Relay
            } else {
                PathKind::Direct
            };
            time::timeout(Duration::from_secs(3), conn.wait_for_path(path)).await??;
            Ok::<_, anyhow::Error>(conn)
        })?;

        previews(&client, socket_dir.path())?;
        runtime.block_on(async {
            assert!(conn.same_link(&client.connection().await?));
            files_round_trip(&conn, root.path()).await?;
            terminals(&conn).await?;
            forwarding(&conn, &tcp, &socket, socket_dir.path()).await?;
            tty.await??;
            Ok::<_, anyhow::Error>(())
        })?;
        pool.close();
        Ok(())
    })
    .await??;
    publisher.close().await?;
    if let Some(relay) = relay {
        relay.shutdown().await?;
    }

    Ok(())
}
