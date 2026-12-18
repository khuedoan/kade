//! Exercise device approval, reconnects and forwarding through real peer processes.

#![cfg(test)]

mod catalog;
mod copy;
mod copy_destinations;
mod copy_directory_modes;
mod copy_modes;
mod copy_publication;
mod copy_routing;
mod endpoints;
mod remote_cli;
mod reverse;
mod upload_grants;

use anyhow::{Context as _, Result, ensure};
use iroh::endpoint::Connection;
use kade_transport::iroh::address;
use kade_transport::local::UnixListener;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;
use std::{fs, io};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::net::UnixListener as AsyncUnixListener;
use tokio::process::{Child, ChildStderr, Command};
use tokio::time;

fn cli(root: &Path, identity: &str, command_name: &str, args: &[&str]) -> Command {
    let mut command = test_command(root, identity, env!("CARGO_BIN_EXE_kade"));
    command.arg(command_name).args(args);
    command
}

fn test_command(root: &Path, identity: &str, program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(root)
        .env_remove("KADE_SERVER")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_DATA_HOME", root)
        .env("XDG_STATE_HOME", root)
        .env("KADE_IDENTITY_FILE", root.join(identity))
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn peer(root: &Path, identity: &str, args: &[&str]) -> Command {
    cli(root, identity, "peer", args)
}

async fn run(root: &Path, key: &str, args: &[&str], input: &str) -> Result<Output> {
    with_input(peer(root, key, args), input).await
}

async fn with_input(mut command: Command, input: &str) -> Result<Output> {
    let mut child = command.spawn()?;
    child
        .stdin
        .take()
        .expect("pipe")
        .write_all(input.as_bytes())
        .await?;

    Ok(child.wait_with_output().await?)
}

fn output(result: Output) -> Result<String> {
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}

struct Publisher {
    child: Child,
    messages: Lines<BufReader<ChildStderr>>,
    ticket: String,
}

impl Publisher {
    async fn start(root: &Path, mode: &str) -> Result<Self> {
        Self::serve(root, &[mode]).await
    }

    async fn serve(root: &Path, args: &[&str]) -> Result<Self> {
        Self::launch(Self::command_line(root, args)).await
    }

    fn command_line(root: &Path, args: &[&str]) -> Command {
        let mut command = peer(
            root,
            "owner",
            &["serve", "--direct-only", "--session-dir", "."],
        );
        command.args(args);
        command
    }

    async fn launch(mut command: Command) -> Result<Self> {
        let mut child = command.spawn()?;
        let mut lines = BufReader::new(child.stdout.take().expect("pipe")).lines();
        let Some(ticket) = lines.next_line().await? else {
            let result = child.wait_with_output().await?;
            anyhow::bail!(
                "Missing ticket: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        };

        let messages = BufReader::new(child.stderr.take().expect("pipe")).lines();
        Ok(Self {
            child,
            messages,
            ticket,
        })
    }

    async fn command(&mut self, text: &str) -> Result<()> {
        self.child
            .stdin
            .as_mut()
            .expect("pipe")
            .write_all(format!("{text}\n").as_bytes())
            .await?;
        Ok(())
    }

    async fn message(&mut self) -> Result<String> {
        self.messages
            .next_line()
            .await?
            .context("Missing publisher message")
    }
}

async fn request(root: &Path, identity: &str, invitation: &str) -> Result<(Child, String)> {
    let mut client = peer(root, identity, &["pair"]).spawn()?;
    client
        .stdin
        .take()
        .expect("pipe")
        .write_all(invitation.as_bytes())
        .await?;

    let mut lines = BufReader::new(client.stderr.as_mut().expect("pipe")).lines();
    let message = lines.next_line().await?.context("Missing pairing code")?;
    let code = message
        .strip_prefix("Pairing code ")
        .and_then(|s| s.split_once('.'))
        .with_context(|| format!("Unexpected client response {message}"))?
        .0;
    ensure!(code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit()));

    Ok((client, code.to_owned()))
}

fn private_runtime() -> io::Result<tempfile::TempDir> {
    kade_paths::private_tempdir_in(Path::new("/tmp"), "kade-")
}

fn workspace() -> Result<(tempfile::TempDir, UnixListener)> {
    let root = private_runtime()?;
    let socket = UnixListener::bind(root.path().join("tty.sock"))?;
    Ok((root, socket))
}

const HOSTS: &[&str] = &["shared", r#"{"op":"hosts"}"#];

#[tokio::test]
#[ignore = "publishes an ephemeral host key on the public Iroh discovery service"]
async fn public_key_reconnect_requires_a_device_grant() -> Result<()> {
    let (workspace, _socket) = workspace()?;
    let root = workspace.path();
    let host = output(run(root, "owner", &["id"], "").await?)?;
    let client = output(run(root, "client", &["id"], "").await?)?;
    let mut publisher = peer(
        root,
        "owner",
        &["serve", "--session-dir", ".", "--allow", &client],
    )
    .spawn()?;
    let mut lines = BufReader::new(publisher.stdout.take().expect("pipe")).lines();
    let key = lines
        .next_line()
        .await?
        .context("Missing host public key")?;
    assert_eq!(key, host);
    for _ in 0..2 {
        assert!(output(run(root, "client", HOSTS, &key).await?)?.contains("hosts"));
    }
    let denied = run(root, "other", HOSTS, &key).await?;
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("device not allowed"));
    publisher.kill().await?;
    Ok(())
}

#[tokio::test]
async fn short_commands_release_their_publisher_slots() -> Result<()> {
    time::timeout(Duration::from_secs(60), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;
        let (client, code) = request(root, "client", &host.ticket).await?;
        host.command(&format!("accept {code}")).await?;
        let ticket = output(client.wait_with_output().await?)?;

        for n in 1..=80 {
            let reply = output(run(root, "client", HOSTS, &ticket).await?)
                .with_context(|| format!("Command {n}"))?;
            assert!(reply.contains("hosts"));
        }

        Ok(())
    })
    .await?
}

#[tokio::test]
async fn only_the_approved_device_can_connect_and_reconnect() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;
        assert!(host.ticket.starts_with("kadepair2."));
        assert!(host.message().await?.contains("accept CODE"));

        let automatic = host.ticket.replace("kadepair2.", "kadepair1.");
        let public = address::ticket(&address::parse_ticket(&automatic)?)?;
        assert!(!run(root, "left", HOSTS, &automatic).await?.status.success());

        let (left, right) = tokio::try_join!(
            request(root, "left", &host.ticket),
            request(root, "right", &host.ticket)
        )?;
        let (mut left, a) = left;
        let (right, b) = right;
        let left_id = output(run(root, "left", &["id"], "").await?)?;
        let right_id = output(run(root, "right", &["id"], "").await?)?;
        assert_ne!(a, b);

        let mut expected = [
            format!("Pending {a} {left_id}"),
            format!("Pending {b} {right_id}"),
        ];
        expected.sort();
        let mut announced = [host.message().await?, host.message().await?];
        announced.sort();
        assert_eq!(announced, expected);

        host.command("pending").await?;
        assert_eq!([host.message().await?, host.message().await?], expected);
        assert_eq!(host.message().await?, "2 pending requests");
        assert!(!run(root, "right", HOSTS, &public).await?.status.success());
        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");

        host.command(&format!("accept {b}")).await?;
        assert_eq!(host.message().await?, format!("Paired {right_id}"));
        let ticket = output(right.wait_with_output().await?)?;
        assert_eq!(ticket, public);
        assert!(!left.wait().await?.success());
        assert_eq!(
            output(run(root, "owner", &["devices"], "").await?)?,
            right_id
        );

        assert!(
            !run(root, "left", &["pair"], &host.ticket)
                .await?
                .status
                .success()
        );
        assert!(!run(root, "left", HOSTS, &ticket).await?.status.success());
        assert!(output(run(root, "right", HOSTS, &ticket).await?)?.contains("hosts"));
        host.child.kill().await?;

        let mut manual = Publisher::serve(root, &["--allow", &left_id]).await?;
        assert!(output(run(root, "left", HOSTS, &manual.ticket).await?)?.contains("hosts"));
        assert!(
            !run(root, "right", HOSTS, &manual.ticket)
                .await?
                .status
                .success()
        );
        manual.child.kill().await?;

        let mut restarted = Publisher::start(root, "--paired").await?;
        assert!(output(run(root, "right", HOSTS, &restarted.ticket).await?)?.contains("hosts"));
        assert!(
            !run(root, "left", HOSTS, &restarted.ticket)
                .await?
                .status
                .success()
        );

        output(run(root, "owner", &["revoke", &right_id], "").await?)?;
        while run(root, "right", HOSTS, &restarted.ticket)
            .await?
            .status
            .success()
        {
            time::sleep(Duration::from_millis(100)).await;
        }

        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");
        restarted.child.kill().await?;

        Ok(())
    })
    .await?
}

#[tokio::test]
async fn reject_one_request_then_cancel_the_invitation() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;
        host.message().await?;

        let (mut left, first) = request(root, "left", &host.ticket).await?;
        assert!(host.message().await?.contains(&first));
        host.command(&format!("reject {first}")).await?;
        assert!(host.message().await?.starts_with("Rejected "));
        assert!(!left.wait().await?.success());

        let (mut right, second) = request(root, "right", &host.ticket).await?;
        assert!(host.message().await?.contains(&second));
        host.command(&format!("accept {first}")).await?;
        assert!(host.message().await?.contains("No pending request"));

        host.command("cancel").await?;
        assert_eq!(host.message().await?, "Invitation canceled");
        assert!(!right.wait().await?.success());

        assert!(
            !run(root, "left", &["pair"], &host.ticket)
                .await?
                .status
                .success()
        );
        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");

        Ok(())
    })
    .await?
}

#[tokio::test]
async fn closing_the_owner_console_cancels_pending_requests() -> Result<()> {
    time::timeout(Duration::from_secs(20), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;
        host.message().await?;

        let (mut client, code) = request(root, "client", &host.ticket).await?;
        assert!(host.message().await?.contains(&code));

        drop(host.child.stdin.take());
        assert!(host.message().await?.contains("Invitation canceled"));
        assert!(!client.wait().await?.success());
        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");
        assert!(host.child.try_wait()?.is_none());

        Ok(())
    })
    .await?
}

#[tokio::test]
async fn approved_client_stops_when_workspace_discovery_fails() -> Result<()> {
    use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
    use kade_protocol::api::framing::{PROBE, PUBLISHED_PEER};
    use kade_protocol::{ErrorCode, frame};
    use tokio::io::AsyncReadExt as _;

    time::timeout(Duration::from_secs(25), async {
        let (workspace, listener) = workspace()?;
        listener.set_nonblocking(true)?;
        let listener = AsyncUnixListener::from_std(listener)?;
        let root = workspace.path();

        let mut host = Publisher::start(root, "--pair-confirm").await?;
        let (client, code) = request(root, "client", &host.ticket).await?;
        host.command(&format!("accept {code}")).await?;
        let ticket = output(client.wait_with_output().await?)?;

        let mut probe = Vec::new();
        frame::write_frame(&mut probe, PROBE, &WORKSPACE_PROTOCOL.to_be_bytes())?;
        let mut unknown = Vec::new();
        ErrorCode::UnknownOperation.write(&mut unknown, "")?;

        for operation in ["server.info", "session.list"] {
            let json = format!(r#"{{"op":"{operation}"}}"#);
            let args = ["api", "request", &json];

            let workspace = async {
                let (mut stream, _) = listener.accept().await?;
                let mut header = [0; frame::HEADER_LEN];
                stream.read_exact(&mut header).await?;
                let (tag, len) = frame::decode_header(header)?;
                assert_eq!(tag, PUBLISHED_PEER);
                let mut body = vec![0; len];
                stream.read_exact(&mut body).await?;
                let peer: serde_json::Value = serde_json::from_slice(&body)?;
                let key = iroh::SecretKey::from_bytes(
                    &fs::read(root.join("client"))?.try_into().unwrap(),
                );
                assert_eq!(
                    peer,
                    serde_json::json!({
                        "id": key.public().as_bytes(), "forward": [], "reverse": []
                    })
                );
                let mut received = vec![0; probe.len()];
                stream.read_exact(&mut received).await?;
                assert_eq!(received, probe);
                stream.write_all(&unknown).await?;
                drop(stream);

                Ok::<_, anyhow::Error>(())
            };

            let (response, ()) = tokio::try_join!(run(root, "client", &args, &ticket), workspace)?;
            assert!(!response.status.success());
        }

        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_client_killed_before_owner_approval_is_never_saved() -> Result<()> {
    time::timeout(Duration::from_secs(25), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;
        host.message().await?;

        let (mut client, code) = request(root, "client", &host.ticket).await?;
        assert!(host.message().await?.contains(&code));
        client.kill().await?;
        time::sleep(Duration::from_secs(1)).await;

        host.command(&format!("accept {code}")).await?;
        let message = host.message().await?;
        assert!(
            message.starts_with("No pending request") || message.starts_with("No response"),
            "{message}"
        );
        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");

        Ok(())
    })
    .await?
}

async fn pairing_stream(invitation: &str) -> Result<(iroh::Endpoint, Connection, Vec<u8>)> {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode};

    let encoded = invitation.strip_prefix("kadepair2.").expect("invitation");
    let mut ticket: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?;
    let token = URL_SAFE_NO_PAD.decode(ticket["invite"].take().as_str().expect("token"))?;
    let address: iroh::EndpointAddr = serde_json::from_value(ticket)?;

    let client = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await?;
    let connection = client.connect(address, b"kade/pair/2").await?;

    Ok((client, connection, token))
}

#[tokio::test]
async fn an_incomplete_pairing_request_leaves_the_invitation_open() -> Result<()> {
    use iroh::endpoint::ConnectionError;

    time::timeout(Duration::from_secs(20), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;

        let (client, connection, token) = pairing_stream(&host.ticket).await?;
        let (mut send, _recv) = connection.open_bi().await?;
        send.write_all(&token[..31]).await?;
        send.finish()?;

        let closed = connection.closed().await;
        assert!(
            matches!(closed, ConnectionError::ApplicationClosed(ref error)
            if error.error_code == 3u32.into() && error.reason == b"Pairing failed"[..]),
            "{closed}"
        );
        client.close().await;
        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");

        let (retry, code) = request(root, "retry", &host.ticket).await?;
        host.command(&format!("accept {code}")).await?;
        let ticket = output(retry.wait_with_output().await?)?;
        assert!(output(run(root, "retry", HOSTS, &ticket).await?)?.contains("hosts"));

        Ok(())
    })
    .await?
}

#[tokio::test]
async fn cancel_after_approval_blocks_the_client_response() -> Result<()> {
    use iroh::endpoint::WriteError;

    time::timeout(Duration::from_secs(20), async {
        let (workspace, _socket) = workspace()?;
        let root = workspace.path();
        let mut host = Publisher::start(root, "--pair-confirm").await?;
        host.message().await?;

        let (client, connection, token) = pairing_stream(&host.ticket).await?;
        let (mut send, mut recv) = connection.open_bi().await?;
        send.write_all(&token).await?;
        let mut status = [0];
        recv.read_exact(&mut status).await?;
        assert_eq!(status, [3]);

        let pending = host.message().await?;
        let code = pending.split_whitespace().nth(1).context("Missing code")?;
        host.command(&format!("accept {code}")).await?;
        let mut challenge = [0; 33];
        recv.read_exact(&mut challenge).await?;
        assert_eq!(challenge[0], 4);
        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");

        host.command("cancel").await?;
        recv.read_exact(&mut status).await?;
        assert_eq!(status, [1]);
        recv.read_to_end(0).await?;

        let late = send
            .write_all(&challenge[1..])
            .await
            .and_then(|()| send.finish().map_err(WriteError::from));
        assert!(matches!(
            late,
            Ok(())
                | Err(WriteError::Stopped(_)
                    | WriteError::ConnectionLost(_)
                    | WriteError::ClosedStream)
        ));

        assert_eq!(output(run(root, "owner", &["devices"], "").await?)?, "");
        client.close().await;
        Ok(())
    })
    .await?
}
