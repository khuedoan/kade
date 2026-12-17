use super::Publisher;
use crate::publisher;
use anyhow::Result;
use kade_transport::iroh::runtime;
use std::fs;
use std::num::NonZeroU16;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream, UnixListener};
use tokio::time;

#[tokio::test]
async fn an_iroh_forward_can_listen_on_an_owner_only_unix_socket() -> Result<()> {
    use kade_client::forwarding::UnixForward;
    use kade_protocol::tunnel::Target;
    use std::io::{Read, Write};
    use std::net::Shutdown;
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    let root = tempfile::tempdir()?;
    let reports = root.path().join("reports.sock");
    let socket = UnixListener::bind(&reports)?;
    let publisher = Publisher::start(publisher::Services {
        sockets: [("reports".parse()?, reports)].into(),
        ..publisher::Services::new(root.path().into())
    })
    .await?;

    let local = root.path().join("client.sock");
    let connecting = publisher.client(move |client| {
        fs::write(&local, b"already here")?;
        let target: Target = "reports".parse()?;
        let client = Arc::new(client);
        let close_runtime = runtime()?;
        let close =
            |forward: UnixForward| close_runtime.block_on(forward.wait_until(async { Ok(()) }));

        assert!(client.forward_unix(&target, &local).is_err());
        assert_eq!(fs::read(&local)?, b"already here");
        fs::remove_file(&local)?;

        let forward = client.forward_unix(&target, &local)?;
        assert_eq!(fs::symlink_metadata(&local)?.mode() & 0o777, 0o600);

        let mut client_stream = UnixStream::connect(&local)?;
        client_stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        Write::write_all(&mut client_stream, b"client input")?;
        client_stream.shutdown(Shutdown::Write)?;

        let mut reply = Vec::new();
        Read::read_to_end(&mut client_stream, &mut reply)?;
        assert_eq!(reply, b"publisher reply");

        close(forward)?;
        assert!(!local.exists());

        let forward = client.forward_unix(&target, &local)?;
        fs::remove_file(&local)?;
        fs::write(&local, b"replacement")?;
        close(forward)?;
        assert_eq!(fs::read(&local)?, b"replacement");

        let parent = local.parent().unwrap();
        let width = 100 - parent.as_os_str().as_encoded_bytes().len() - 1;
        let long = parent.join("d".repeat(width));
        fs::create_dir(&long)?;
        let path = long.join("s");
        let forward = client.forward_unix(&target, &path)?;
        assert!(path.exists());

        if cfg!(target_os = "linux") {
            let renamed = parent.join("moved");
            fs::rename(long, &renamed)?;
            close(forward)?;
            assert!(!renamed.join("s").exists());
        } else {
            close(forward)?;
            assert!(!path.exists());
        }

        Ok(())
    });

    time::timeout(Duration::from_secs(15), async {
        let (mut stream, _) = socket.accept().await?;
        let mut request = Vec::new();
        stream.read_to_end(&mut request).await?;
        assert_eq!(request, b"client input");

        stream.write_all(b"publisher reply").await?;
        stream.shutdown().await?;
        connecting.await??;
        Ok::<(), anyhow::Error>(())
    })
    .await??;

    publisher.close().await
}

#[tokio::test]
async fn a_reverse_forward_owns_only_its_allowed_loopback_listener() -> Result<()> {
    use std::net::Ipv4Addr;
    use tokio::sync::oneshot;

    let root = tempfile::tempdir()?;
    let candidate = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let remote = NonZeroU16::new(candidate.local_addr()?.port()).unwrap();
    drop(candidate);

    let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let local = NonZeroU16::new(backend.local_addr()?.port()).unwrap();

    let candidate = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let unlisted = NonZeroU16::new(candidate.local_addr()?.port()).unwrap();
    drop(candidate);

    let publisher = Publisher::start(publisher::Services {
        reverse: [remote].into(),
        ..publisher::Services::new(root.path().into())
    })
    .await?;

    let (ready, started) = oneshot::channel();
    let (stop, stopping) = oneshot::channel();
    let forwarding = publisher.client(move |client| {
        runtime()?.block_on(async {
            assert!(client.reverse_tcp(unlisted, local).await.is_err());
            let forward = client.reverse_tcp(remote, local).await?;
            assert!(client.reverse_tcp(remote, local).await.is_err());
            ready.send(()).unwrap();
            Ok(forward.wait_until(async { Ok(stopping.await?) }).await?)
        })
    });

    time::timeout(Duration::from_secs(15), async {
        started.await?;
        let mut remote_stream = TcpStream::connect((Ipv4Addr::LOCALHOST, remote.get())).await?;
        let (mut local_stream, _) = backend.accept().await?;

        remote_stream.write_all(b"host request").await?;
        remote_stream.shutdown().await?;
        let mut request = Vec::new();
        local_stream.read_to_end(&mut request).await?;
        assert_eq!(request, b"host request");

        local_stream.write_all(b"client response").await?;
        local_stream.shutdown().await?;
        let mut response = Vec::new();
        remote_stream.read_to_end(&mut response).await?;
        assert_eq!(response, b"client response");

        stop.send(()).unwrap();
        forwarding.await??;
        let _rebound = TcpListener::bind((Ipv4Addr::LOCALHOST, remote.get())).await?;
        Ok::<(), anyhow::Error>(())
    })
    .await??;

    publisher.close().await
}

#[tokio::test]
async fn ssh_agent_and_named_reverse_sockets_use_private_listeners_until_disconnect() -> Result<()>
{
    use kade_protocol::tunnel::SSH_AGENT_SOCKET;
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::net::UnixStream;
    use tokio::sync::oneshot;

    let workspace = tempfile::tempdir()?;
    fs::set_permissions(workspace.path(), fs::Permissions::from_mode(0o700))?;

    let local = tempfile::tempdir()?;
    let socket = local.path().join("agent.sock");
    let agent = UnixListener::bind(&socket)?;
    let backend_socket = local.path().join("backend.sock");
    let backend = UnixListener::bind(&backend_socket)?;
    let named_socket = workspace.path().join("reverse-build.sock");
    drop(UnixListener::bind(&named_socket)?);

    let publisher = Publisher::start(publisher::Services {
        reverse_sockets: ["build".parse()?].into(),
        ssh_agent: true,
        ..publisher::Services::new(workspace.path().into())
    })
    .await?;

    let (ready, started) = oneshot::channel();
    let (stop, stopping) = oneshot::channel();
    let (stop_named, named_stopping) = oneshot::channel();
    let forwarding = publisher.client(move |client| {
        runtime()?.block_on(async {
            let forward = client.forward_ssh_agent(socket.clone()).await?;
            assert!(client.forward_ssh_agent(socket).await.is_err());

            assert!(
                client
                    .reverse_socket("missing".parse()?, backend_socket.clone())
                    .await
                    .is_err()
            );
            let named = client
                .reverse_socket("build".parse()?, backend_socket)
                .await?;

            ready.send(()).unwrap();
            tokio::try_join!(
                forward.wait_until(async { Ok(stopping.await?) }),
                named.wait_until(async { Ok(named_stopping.await?) }),
            )?;
            Ok(())
        })
    });

    let forwarded_socket = workspace.path().join(SSH_AGENT_SOCKET);
    time::timeout(Duration::from_secs(15), async {
        started.await?;
        assert_eq!(
            fs::metadata(&forwarded_socket)?.permissions().mode() & 0o777,
            0o600
        );

        let mut remote = UnixStream::connect(&forwarded_socket).await?;
        let (mut local, _) = agent.accept().await?;
        let identities_request = [0, 0, 0, 1, 11];
        remote.write_all(&identities_request).await?;
        let mut request = [0; 5];
        local.read_exact(&mut request).await?;
        assert_eq!(request, identities_request);

        let empty_identities = [0, 0, 0, 5, 12, 0, 0, 0, 0];
        local.write_all(&empty_identities).await?;
        let mut response = [0; 9];
        remote.read_exact(&mut response).await?;
        assert_eq!(response, empty_identities);

        let mut build = UnixStream::connect(&named_socket).await?;
        let (mut backend, _) = backend.accept().await?;
        build.write_all(b"run").await?;
        let mut command = [0; 3];
        backend.read_exact(&mut command).await?;
        assert_eq!(&command, b"run");

        backend.write_all(b"done").await?;
        let mut response = [0; 4];
        build.read_exact(&mut response).await?;
        assert_eq!(&response, b"done");

        stop.send(()).unwrap();
        let replacement = workspace.path().join("new.sock");
        let successor = UnixListener::bind(&replacement)?;
        fs::rename(replacement, &named_socket)?;
        stop_named.send(()).unwrap();
        forwarding.await??;
        assert!(!forwarded_socket.exists());

        let mut client = UnixStream::connect(&named_socket).await?;
        let (mut server, _) = successor.accept().await?;
        client.write_all(b"new").await?;
        server.read_exact(&mut command).await?;
        assert_eq!(&command, b"new");

        Ok::<_, anyhow::Error>(())
    })
    .await??;

    publisher.close().await
}
