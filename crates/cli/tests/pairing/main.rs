//! Exercise device approval, reconnects and forwarding through real peer processes.

#![cfg(test)]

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
