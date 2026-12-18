use super::{Publisher, cli, output, private_runtime, request, run, with_input, workspace};
use anyhow::{Context as _, Result, ensure};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use std::{fs, io};
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::process::{Child, Command};
use tokio::task::JoinSet;
use tokio::time;

#[tokio::test]
async fn explicit_host_routes_a_forward_without_a_ticket_on_stdin() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let service = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let endpoint = service.local_addr()?.to_string();
        let host =
            Publisher::serve(root, &["--allow", &client, "--forward-endpoint", &endpoint]).await?;
        output(
            cli(
                root,
                "client",
                "hosts",
                &["add", "--local", "Tower", &host.ticket],
            )
            .output()
            .await?,
        )?;
        let mut child = cli(
            root,
            "client",
            "forward",
            &["new", "--server", "Tower", "-L", &format!("0:{endpoint}")],
        )
        .env("KADE_SERVER", "unknown-host")
        .stdin(Stdio::null())
        .spawn()?;
        let mut lines = BufReader::new(child.stdout.take().context("missing stdout")?).lines();
        let Some(line) = lines.next_line().await? else {
            output(child.wait_with_output().await?)?;
            anyhow::bail!("Missing forward address");
        };
        let local = tcp_bound(&line, "Local ")?;
        exchange(
            TcpStream::connect(local).await?,
            service.accept(),
            b"from Tower",
        )
        .await?;
        interrupt(&child).await?;
        output(child.wait_with_output().await?)?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn foreground_forwards_route_each_mapping_and_clean_up_on_stop() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let ipv6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await?;
        let tcp_destination = format!("localhost:{}", tcp.local_addr()?.port());
        let ipv6_destination = ipv6.local_addr()?;
        let host_socket = root.join("service.sock");
        let unix = UnixListener::bind(&host_socket)?;
        let local_socket = root.join("local.sock");
        let remote_socket = root.join("remote.sock");
        let mut host = Publisher::serve(
            root,
            &[
                "--allow",
                &client,
                "--forward-endpoint",
                &tcp_destination,
                "--forward-endpoint",
                host_socket.to_str().context("test path")?,
                "--reverse-listen",
                "127.0.0.1:0",
                "--reverse-listen",
                remote_socket.to_str().context("test path")?,
            ],
        )
        .await?;
        let mappings = [
            "-L",
            &format!("0:{tcp_destination}"),
            "-L",
            &format!("{}:{}", local_socket.display(), host_socket.display()),
            "-R",
            &format!("0:{ipv6_destination}"),
            "-R",
            &format!("0:{}", host_socket.display()),
            "-R",
            &format!("{}:{ipv6_destination}", remote_socket.display()),
        ];
        let (child, bound) = start(root, &mappings, &host.ticket).await?;
        let local = tcp_bound(&bound[0], "Local ")?;
        let reverse_tcp = tcp_bound(&bound[2], "Host ")?;
        let reverse_unix = tcp_bound(&bound[3], "Host ")?;
        ensure!(reverse_tcp != reverse_unix);
        ensure!(bound[1] == format!("Local {}", local_socket.display()));
        ensure!(bound[4] == format!("Host {}", remote_socket.display()));
        for socket in [&local_socket, &remote_socket] {
            ensure!(socket.metadata()?.permissions().mode() & 0o777 == 0o600);
        }

        exchange(TcpStream::connect(local).await?, tcp.accept(), b"local TCP").await?;
        exchange(
            UnixStream::connect(&local_socket).await?,
            unix.accept(),
            b"local Unix",
        )
        .await?;
        exchange(
            TcpStream::connect(reverse_tcp).await?,
            ipv6.accept(),
            b"reverse TCP",
        )
        .await?;
        exchange(
            TcpStream::connect(reverse_unix).await?,
            unix.accept(),
            b"reverse to Unix",
        )
        .await?;
        exchange(
            UnixStream::connect(&remote_socket).await?,
            ipv6.accept(),
            b"reverse from Unix",
        )
        .await?;

        stop_with_replacement(child, &local_socket).await?;
        for address in [local, reverse_tcp, reverse_unix] {
            ensure!(TcpStream::connect(address).await.is_err());
        }
        ensure!(!remote_socket.exists());

        stop_during_outage(
            root,
            &mut host,
            &["-L", mappings[3], "-L", mappings[1]],
            &local_socket,
        )
        .await?;
        Ok(())
    })
    .await?
}

async fn stop_during_outage(
    root: &Path,
    host: &mut Publisher,
    mappings: &[&str],
    socket: &Path,
) -> Result<()> {
    let (mut child, _) = start(root, mappings, &host.ticket).await?;
    signal(&host.child).await?;
    ensure!(host.child.wait().await?.success());
    ensure!(socket.exists());
    let listing = output(cli(root, "client", "forward", &["list"]).output().await?)?;
    let id = listing
        .lines()
        .find(|line| line.split('\t').nth(2) == socket.to_str())
        .and_then(|line| line.split('\t').next())
        .context("Local socket missing from list during outage")?;
    output(
        cli(root, "client", "forward", &["close", id])
            .output()
            .await?,
    )?;
    ensure!(!socket.exists());
    ensure!(child.try_wait()?.is_none());
    interrupt(&child).await?;
    output(child.wait_with_output().await?)?;
    Ok(())
}

async fn stop_with_replacement(child: Child, socket: &Path) -> Result<()> {
    fs::rename(socket, socket.with_extension("old"))?;
    fs::write(socket, b"replacement")?;
    signal(&child).await?;
    output(child.wait_with_output().await?)?;
    ensure!(fs::read(socket)? == b"replacement");
    fs::remove_file(socket)?;
    Ok(())
}

#[tokio::test]
async fn foreground_forwards_reject_ungranted_endpoints_and_roll_back() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let tcp = backend.local_addr()?;
        let local = root.join("local.sock");
        let remote = root.join("remote.sock");
        let ungranted = root.join("ungranted.sock");
        let replaced = root.join("granted");
        fs::create_dir(&replaced)?;
        fs::set_permissions(&replaced, fs::Permissions::from_mode(0o700))?;
        let replaced_socket = replaced.join("listener.sock");
        let mut host = Publisher::serve(
            root,
            &[
                "--allow",
                &client,
                "--forward-endpoint",
                &tcp.to_string(),
                "--reverse-listen",
                remote.to_str().context("test path")?,
                "--reverse-listen",
                replaced_socket.to_str().context("test path")?,
            ],
        )
        .await?;
        let local_mapping = format!("{}:{tcp}", local.display());
        let remote_mapping = format!("{}:{tcp}", remote.display());

        for denied in [
            vec!["-L", &format!("0:{}", ungranted.display())],
            vec!["-L", &format!("0:localhost:{}", tcp.port())],
            vec!["-R", &format!("{}:{tcp}", ungranted.display())],
            vec!["-R", &format!("*:0:{tcp}")],
            vec!["-L", &local_mapping, "-R", &format!("0:{tcp}")],
            vec!["-R", &remote_mapping, "-R", &format!("0:{tcp}")],
        ] {
            deny(root, &denied, &host.ticket).await?;
            ensure!(!local.exists() && !remote.exists() && !ungranted.exists());
        }

        fs::write(&remote, b"preserve")?;
        deny(root, &["-R", &remote_mapping], &host.ticket).await?;
        ensure!(fs::read(&remote)? == b"preserve");
        fs::remove_file(&remote)?;
        symlink(&ungranted, &remote)?;
        deny(root, &["-R", &remote_mapping], &host.ticket).await?;
        ensure!(fs::read_link(&remote)? == ungranted);
        ensure!(!ungranted.exists());

        fs::rename(&replaced, root.join("old"))?;
        fs::create_dir(&replaced)?;
        fs::set_permissions(&replaced, fs::Permissions::from_mode(0o700))?;
        deny(
            root,
            &["-R", &format!("{}:{tcp}", replaced_socket.display())],
            &host.ticket,
        )
        .await?;
        ensure!(!replaced_socket.exists());

        signal(&host.child).await?;
        ensure!(host.child.wait().await?.success());
        let host = Publisher::serve(root, &["--allow", &client]).await?;
        deny(root, &["-L", &local_mapping], &host.ticket).await?;
        ensure!(!local.exists());
        Ok(())
    })
    .await?
}

async fn start(root: &Path, mappings: &[&str], ticket: &str) -> Result<(Child, Vec<String>)> {
    let mut child = cli(root, "client", "forward", &["new"])
        .args(mappings)
        .spawn()?;
    child
        .stdin
        .take()
        .context("missing stdin")?
        .write_all(ticket.as_bytes())
        .await?;
    let mut lines = BufReader::new(child.stdout.take().context("missing stdout")?).lines();
    let mut addresses = Vec::new();
    for _ in mappings.as_chunks::<2>().0 {
        let Some(line) = lines.next_line().await? else {
            output(child.wait_with_output().await?)?;
            anyhow::bail!("Missing forward address");
        };
        addresses.push(line);
    }
    Ok((child, addresses))
}

async fn deny(root: &Path, mappings: &[&str], ticket: &str) -> Result<()> {
    let mut command = cli(root, "client", "forward", &["new"]);
    command.args(mappings);
    let result = with_input(command, ticket).await?;
    ensure!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    ensure!(
        {
            let error = String::from_utf8_lossy(&result.stderr);
            error.contains("Host could not open the requested service")
                || error.contains("The host forward address is in use")
        },
        "{result:?}"
    );
    Ok(())
}

async fn signal(child: &Child) -> Result<()> {
    send_signal(child, "-TERM").await
}

async fn interrupt(child: &Child) -> Result<()> {
    send_signal(child, "-INT").await
}

async fn send_signal(child: &Child, signal: &str) -> Result<()> {
    let pid = child.id().context("Process stopped before shutdown")?;
    ensure!(
        Command::new("kill")
            .args([signal, &pid.to_string()])
            .status()
            .await?
            .success()
    );
    Ok(())
}

fn tcp_bound(line: &str, direction: &str) -> Result<SocketAddr> {
    let address: SocketAddr = line
        .strip_prefix(direction)
        .context("Wrong direction")?
        .parse()?;
    ensure!(
        address.ip() == Ipv4Addr::LOCALHOST && address.port() != 0,
        "{address}"
    );
    Ok(address)
}

#[tokio::test]
async fn foreground_forwards_keep_addresses_after_publisher_restart() -> Result<()> {
    time::timeout(Duration::from_secs(60), async {
        let workspace = private_runtime()?;
        let root = workspace.path();
        let mut workspace_host = start_workspace(root).await?;

        let client = output(run(root, "client", &["id"], "").await?)?;
        let port = udp_port()?;
        let host_backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let client_backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let destination = host_backend.local_addr()?.to_string();
        let remote_mapping = format!("0:{}", client_backend.local_addr()?);
        let remote_path = root.join("remote.sock");
        let unix_mapping = format!("{}:{}", remote_path.display(), client_backend.local_addr()?);
        let args = [
            "--allow",
            &client,
            "--port",
            &port,
            "--forward-endpoint",
            &destination,
            "--reverse-listen",
            "0",
            "--reverse-listen",
            remote_path.to_str().context("socket path")?,
        ];
        let mut host = Publisher::serve(root, &args).await?;
        let block = workspace_shell(root, &host.ticket).await?;
        let before = sessions(root, &host.ticket).await?;
        ensure!(before.contains("Reconnect"));
        let local_mapping = format!("0:{destination}");
        let (mut child, bound) = start(
            root,
            &[
                "-L",
                &local_mapping,
                "-R",
                &remote_mapping,
                "-R",
                &unix_mapping,
            ],
            &host.ticket,
        )
        .await?;
        let local = tcp_bound(&bound[0], "Local ")?;
        let remote = tcp_bound(&bound[1], "Host ")?;

        exchange(
            TcpStream::connect(local).await?,
            host_backend.accept(),
            b"before",
        )
        .await?;
        exchange(
            TcpStream::connect(remote).await?,
            client_backend.accept(),
            b"before",
        )
        .await?;
        exchange(
            UnixStream::connect(&remote_path).await?,
            client_backend.accept(),
            b"before Unix",
        )
        .await?;
        let (active, _backend) = open_connection(local, &host_backend).await?;

        signal(&host.child).await?;
        ensure!(host.child.wait().await?.success());
        ensure!(!remote_path.exists());
        ensure!(
            TcpListener::bind(local).await.is_err(),
            "Local listener closed during outage"
        );
        ensure!(child.try_wait()?.is_none());
        expect_disconnect(active).await?;

        let host = Publisher::serve(root, &args).await?;
        ensure!(
            before == sessions(root, &host.ticket).await?,
            "Workspace sessions changed across publisher restart"
        );
        let mut echoes = JoinSet::new();
        echoes.spawn(echo(host_backend));
        echoes.spawn(echo(client_backend));
        wait_for_tcp(local, &mut child).await?;
        wait_for_tcp(remote, &mut child).await?;
        while !remote_path.exists() {
            ensure!(
                child.try_wait()?.is_none(),
                "Unix forward exited during reconnect"
            );
            time::sleep(Duration::from_millis(25)).await;
        }
        probe(UnixStream::connect(&remote_path).await?).await?;
        interrupt(&child).await?;
        output(child.wait_with_output().await?)?;
        ensure!(TcpStream::connect(local).await.is_err());
        ensure!(TcpStream::connect(remote).await.is_err());
        ensure!(!remote_path.exists());
        ensure!(workspace_host.try_wait()?.is_none());
        check_workspace_shell(root, &host.ticket, &block).await?;
        Ok(())
    })
    .await?
}

async fn open_connection(
    address: SocketAddr,
    backend: &TcpListener,
) -> Result<(TcpStream, TcpStream)> {
    let mut client = TcpStream::connect(address).await?;
    client.write_all(b"one connection").await?;
    let (mut service, _) = backend.accept().await?;
    let mut message = [0; 14];
    service.read_exact(&mut message).await?;
    ensure!(&message == b"one connection");
    Ok((client, service))
}

async fn expect_disconnect(mut stream: TcpStream) -> Result<()> {
    let read = stream.read(&mut [0]).await;
    ensure!(
        matches!(&read, Ok(0))
            || matches!(&read, Err(error) if error.kind() == io::ErrorKind::ConnectionReset),
        "Old connection stayed open: {read:?}"
    );
    Ok(())
}

async fn start_workspace(root: &Path) -> Result<Child> {
    let socket = root.join("tty.sock");
    let mut workspace = cli(root, "owner", "host", &["--bare"])
        .env("KADE_SOCKET", &socket)
        .env("KADE_RESUME", "0")
        .env("SHELL", "/bin/sh")
        .spawn()?;
    while !socket.exists() {
        ensure!(workspace.try_wait()?.is_none(), "Workspace exited");
        time::sleep(Duration::from_millis(10)).await;
    }
    Ok(workspace)
}

async fn sessions(root: &Path, ticket: &str) -> Result<String> {
    output(
        cli(root, "client", "session", &["list", "--server", ticket])
            .output()
            .await?,
    )
}

async fn workspace_shell(root: &Path, ticket: &str) -> Result<String> {
    output(
        cli(
            root,
            "client",
            "session",
            &["new", "Reconnect", "--server", ticket],
        )
        .output()
        .await?,
    )?;
    let window = output(
        cli(
            root,
            "client",
            "window",
            &[
                "new",
                "--session",
                "Reconnect",
                "--server",
                ticket,
                "--",
                "/bin/sh",
                "-c",
                "export KADE_TEST_MARKER=forward; exec /bin/sh",
            ],
        )
        .output()
        .await?,
    )?;
    let window: serde_json::Value = serde_json::from_str(&window)?;
    Ok(window["layout"]["blocks"][0]
        .as_str()
        .context("Missing shell block")?
        .to_owned())
}

async fn check_workspace_shell(root: &Path, ticket: &str, block: &str) -> Result<()> {
    output(
        cli(
            root,
            "client",
            "send",
            &[
                "--server",
                ticket,
                "--submit",
                block,
                r#"test "$KADE_TEST_MARKER" = forward && exit 23"#,
            ],
        )
        .output()
        .await?,
    )?;
    let exited = cli(
        root,
        "client",
        "wait",
        &["--server", ticket, "--timeout", "5s", block],
    )
    .output()
    .await?;
    ensure!(exited.status.code() == Some(23), "{exited:?}");
    Ok(())
}

#[tokio::test]
async fn foreground_forward_list_and_close_track_individual_listeners() -> Result<()> {
    time::timeout(Duration::from_secs(40), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let destination = backend.local_addr()?.to_string();
        let reserved = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let reverse_bind = reserved.local_addr()?.to_string();
        drop(reserved);
        let host = Publisher::serve(
            root,
            &[
                "--allow",
                &client,
                "--forward-endpoint",
                &destination,
                "--reverse-listen",
                &reverse_bind,
            ],
        )
        .await?;
        let mapping = format!("0:{destination}");
        let reverse = format!("{reverse_bind}:{destination}");
        let (mut group, bound) =
            start(root, &["-L", &mapping, "-R", &reverse], &host.ticket).await?;
        let (mut other, other_bound) = start(root, &["-L", &mapping], &host.ticket).await?;
        let local = tcp_bound(&bound[0], "Local ")?;
        let remote = tcp_bound(&bound[1], "Host ")?;
        let other_address = tcp_bound(&other_bound[0], "Local ")?;

        let listed = output(cli(root, "client", "forward", &["list"]).output().await?)?;
        let id = |address: SocketAddr| -> Result<&str> {
            let address = address.to_string();
            listed
                .lines()
                .find_map(|line| {
                    let mut fields = line.split('\t');
                    let id = fields.next()?;
                    (fields.nth(1)? == address).then_some(id)
                })
                .context("No listed forward for address")
        };
        ensure!(listed.lines().count() == 3, "{listed}");
        let bad_id = uuid::Uuid::new_v4().to_string();
        let denied = cli(root, "client", "forward", &["close", id(remote)?, &bad_id])
            .output()
            .await?;
        ensure!(!denied.status.success());
        exchange(
            TcpStream::connect(remote).await?,
            backend.accept(),
            b"preflight",
        )
        .await?;

        output(
            cli(root, "client", "forward", &["close", id(remote)?])
                .output()
                .await?,
        )?;
        ensure!(TcpStream::connect(remote).await.is_err());
        ensure!(group.try_wait()?.is_none());
        exchange(
            TcpStream::connect(local).await?,
            backend.accept(),
            b"sibling",
        )
        .await?;

        output(
            cli(root, "client", "forward", &["close", id(local)?])
                .output()
                .await?,
        )?;
        output(group.wait_with_output().await?)?;
        ensure!(other.try_wait()?.is_none());
        exchange(
            TcpStream::connect(other_address).await?,
            backend.accept(),
            b"other process",
        )
        .await?;

        other.kill().await?;
        ensure!(TcpStream::connect(other_address).await.is_err());
        ensure!(output(cli(root, "client", "forward", &["list"]).output().await?)?.is_empty());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn foreground_forwards_stop_when_the_paired_device_loses_access() -> Result<()> {
    time::timeout(Duration::from_secs(40), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let destination = backend.local_addr()?.to_string();
        let mut host = Publisher::serve(
            root,
            &[
                "--pair-confirm",
                "--forward-endpoint",
                &destination,
                "--reverse-listen",
                "0",
            ],
        )
        .await?;
        let (pairing, code) = request(root, "client", &host.ticket).await?;
        host.command(&format!("accept {code}")).await?;
        let ticket = output(pairing.wait_with_output().await?)?;
        let socket = root.join("client.sock");
        let (child, bound) = start(
            root,
            &[
                "-L",
                &format!("{}:{destination}", socket.display()),
                "-R",
                &format!("0:{destination}"),
            ],
            &ticket,
        )
        .await?;
        let reverse = tcp_bound(&bound[1], "Host ")?;
        exchange(
            TcpStream::connect(reverse).await?,
            backend.accept(),
            b"before revoke",
        )
        .await?;

        output(run(root, "owner", &["revoke", &client], "").await?)?;
        let result = child.wait_with_output().await?;
        ensure!(!result.status.success());
        ensure!(
            String::from_utf8_lossy(&result.stderr).contains("Access denied"),
            "{result:?}"
        );
        ensure!(!socket.exists());
        ensure!(TcpStream::connect(reverse).await.is_err());
        ensure!(host.child.try_wait()?.is_none());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn foreground_forwards_stop_when_the_publisher_removes_an_endpoint_grant() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let client = output(run(root, "client", &["id"], "").await?)?;
        let port = udp_port()?;
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let destination = backend.local_addr()?.to_string();
        let mut host = Publisher::serve(
            root,
            &[
                "--allow",
                &client,
                "--port",
                &port,
                "--reverse-listen",
                "0",
                "--forward-endpoint",
                &destination,
            ],
        )
        .await?;
        let mapping = format!("0:{destination}");
        let (child, bound) = start(root, &["-L", &mapping, "-R", &mapping], &host.ticket).await?;
        let local = tcp_bound(&bound[0], "Local ")?;
        let remote = tcp_bound(&bound[1], "Host ")?;
        exchange(
            TcpStream::connect(remote).await?,
            backend.accept(),
            b"before removal",
        )
        .await?;

        signal(&host.child).await?;
        ensure!(host.child.wait().await?.success());
        let _host = Publisher::serve(
            root,
            &[
                "--allow",
                &client,
                "--port",
                &port,
                "--forward-endpoint",
                &destination,
            ],
        )
        .await?;
        let result = child.wait_with_output().await?;
        ensure!(!result.status.success());
        ensure!(
            String::from_utf8_lossy(&result.stderr)
                .contains("Host could not open the requested service"),
            "{result:?}"
        );
        ensure!(TcpStream::connect(local).await.is_err());
        ensure!(TcpStream::connect(remote).await.is_err());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn reverse_port_assignment_requires_the_original_grant_and_device() -> Result<()> {
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode};
    use kade_protocol::tunnel::{Bind, PortReceipt, ReverseListen, ReverseStatus};
    use kade_transport::iroh::service::{Protocol, Refusal, open_service};
    use kade_transport::iroh::{Connection, Error, address};

    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let original = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await?;
        let other = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await?;
        let host = Publisher::serve(
            root,
            &[
                "--allow",
                &original.id().to_string(),
                "--allow",
                &other.id().to_string(),
                "--reverse-listen",
                "127.0.0.1:0",
                "--reverse-listen",
                "0.0.0.0:0",
            ],
        )
        .await?;
        let address = address::parse_ticket(&host.ticket)?;
        let connect = |endpoint: Endpoint| {
            let address = address.clone();
            async move {
                Connection::try_from(
                    endpoint
                        .connect(address, Protocol::Workspace.alpn())
                        .await?,
                )
            }
        };
        let connection = connect(original.clone()).await?;
        let other_connection = connect(other.clone()).await?;
        let grant: Bind = "127.0.0.1:0".parse()?;
        let mut old = grant.reverse_request();
        old[0] = 16;
        ensure!(matches!(
            open_service(&connection, &old).await,
            Err(Error::Refused(Refusal::Unavailable))
        ));

        let (mut send, mut recv) =
            open_service(&connection, &ReverseListen::Open.request(&grant)).await?;
        let mut status = [0];
        recv.read_exact(&mut status).await?;
        ensure!(status == [ReverseStatus::BOUND]);
        let mut bytes = [0; PortReceipt::LEN];
        recv.read_exact(&mut bytes).await?;
        let receipt = PortReceipt::decode(bytes).context("No assigned port")?;
        send.finish()?;
        recv.expect_end().await?;

        let requested = ReverseListen::Resume(receipt);
        let other_grant: Bind = "0.0.0.0:0".parse()?;
        for (connection, request) in [
            (&other_connection, requested.request(&grant)),
            (&connection, requested.request(&other_grant)),
            (
                &connection,
                ReverseListen::Open.request(&receipt.port().to_string().parse()?),
            ),
        ] {
            ensure!(matches!(
                open_service(connection, &request).await,
                Err(Error::Refused(Refusal::Unavailable))
            ));
        }
        ensure!(
            TcpStream::connect((Ipv4Addr::LOCALHOST, receipt.port().get()))
                .await
                .is_err()
        );
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, receipt.port().get())).await?;
        let (_, mut reply) = open_service(&connection, &requested.request(&grant)).await?;
        reply.read_exact(&mut status).await?;
        ensure!(status == [ReverseStatus::IN_USE]);
        reply.expect_end().await?;
        drop(occupied);
        Ok(())
    })
    .await?
}

fn udp_port() -> Result<String> {
    let port = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(port.local_addr()?.port().to_string())
}

async fn echo(listener: TcpListener) -> io::Result<()> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut data = Vec::new();
        if stream.read_to_end(&mut data).await.is_ok() {
            let _sent = stream.write_all(&data).await;
        }
    }
}

async fn probe(mut stream: impl AsyncRead + AsyncWrite + Unpin) -> Result<()> {
    stream.write_all(b"after restart").await?;
    stream.shutdown().await?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).await?;
    ensure!(reply == b"after restart");
    Ok(())
}

async fn wait_for_tcp(address: SocketAddr, child: &mut Child) -> Result<()> {
    loop {
        if let Ok(stream) = TcpStream::connect(address).await
            && time::timeout(Duration::from_millis(300), probe(stream))
                .await
                .is_ok_and(|result| result.is_ok())
        {
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            let mut error = String::new();
            child
                .stderr
                .take()
                .context("missing stderr")?
                .read_to_string(&mut error)
                .await?;
            anyhow::bail!("Forward exited during reconnect. {error}");
        }
        time::sleep(Duration::from_millis(100)).await;
    }
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin, A>(
    mut caller: impl AsyncRead + AsyncWrite + Unpin,
    accept: impl Future<Output = io::Result<(S, A)>>,
    request: &[u8],
) -> Result<()> {
    let caller = async {
        caller.write_all(request).await?;
        caller.shutdown().await?;
        let mut reply = Vec::new();
        caller.read_to_end(&mut reply).await?;
        ensure!(reply == b"reply", "{reply:?}");
        Ok::<_, anyhow::Error>(())
    };
    let backend = async {
        let (mut backend, _) = accept.await?;
        let mut received = Vec::new();
        backend.read_to_end(&mut received).await?;
        ensure!(received == request, "{received:?}");
        backend.write_all(b"reply").await?;
        backend.shutdown().await?;
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(caller, backend)?;
    Ok(())
}
