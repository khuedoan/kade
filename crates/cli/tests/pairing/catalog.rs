//! Require the remote CLI to include its workspace request with service admission.

use anyhow::{Context as _, Result, ensure};
use iroh::endpoint::{Connection, RecvStream, presets};
use iroh::{Endpoint, RelayMode};
use kade_client::api::close_id;
use kade_protocol::api::catalog::{CatalogVersion, WorkspaceSnapshot};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, COMMAND, PROBE, WORKSPACE_CATALOG};
use kade_protocol::{ErrorCode, frame};
use kade_transport::iroh::address;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::BufReader;
use tokio::process::{Child, Command};
use tokio::time;

#[tokio::test]
async fn catalog_and_watch_request_complete_catalogs_before_admission() -> Result<()> {
    time::timeout(Duration::from_secs(25), async {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let host = endpoint().await?;

        exchange(&host, root, &["catalog"], &[1]).await?;
        exchange(&host, root, &["watch"], &[1, 2]).await?;
        exchange(&host, root, &["watch"], &[]).await?;
        host.close().await;
        Ok(())
    })
    .await?
}

async fn endpoint() -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .alpns(vec![b"kade/panes/1".to_vec()])
        .bind()
        .await?)
}

async fn start(host: &Endpoint, root: &Path, args: &[&str]) -> Result<(Child, Connection)> {
    use tokio::io::AsyncWriteExt as _;

    let mut child = Command::new(env!("CARGO_BIN_EXE_kade"))
        .args(["peer", "api"])
        .args(args)
        .current_dir(root)
        .env("KADE_IDENTITY_FILE", root.join("client"))
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let ticket = address::ticket(&host.addr())?;
    child
        .stdin
        .take()
        .context("stdin")?
        .write_all(ticket.as_bytes())
        .await?;

    let connection = host.accept().await.context("Publisher closed")?.await?;
    Ok((child, connection))
}

async fn first_frame(recv: &mut RecvStream, op: u8, body: &[u8]) -> Result<()> {
    let mut expected = vec![1];
    frame::write_frame(&mut expected, op, body)?;
    let mut request = vec![0; expected.len()];
    time::timeout(Duration::from_secs(5), recv.read_exact(&mut request))
        .await
        .context("Request waited for service admission")??;
    assert_eq!(request, expected);
    Ok(())
}

async fn exchange(host: &Endpoint, root: &Path, args: &[&str], revisions: &[u64]) -> Result<()> {
    use tokio::io::AsyncBufReadExt as _;

    let (mut child, connection) = start(host, root, args).await?;
    let (mut send, mut recv) = connection.accept_bi().await?;
    first_frame(&mut recv, CATALOG_SUBSCRIBE, WORKSPACE_CATALOG).await?;
    send.write_all(&[0]).await?;

    let mut lines = BufReader::new(child.stdout.take().context("stdout")?).lines();
    let mut previous = None;
    for &revision in revisions {
        let metadata = json!({
            "protocol": WORKSPACE_PROTOCOL, "epoch": "00000000000000000000000000000001", "revision": revision, "terminals": [], "sessions": [], "windows": [],
            "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
        });
        let mut update = Vec::new();
        frame::write_frame(&mut update, b'h', &[])?;
        let snapshot: WorkspaceSnapshot = serde_json::from_value(metadata)?;
        snapshot.write_after(&mut update, previous.as_ref())?;
        previous = Some(snapshot);
        send.write_all(&update).await?;

        let line = lines.next_line().await?.context("Missing catalog")?;
        let snapshot: Value = serde_json::from_str(&line)?;
        assert_eq!(snapshot["epoch"], "00000000000000000000000000000001");
        assert_eq!(snapshot["revision"], revision);
        assert_eq!(snapshot["windows"], json!([]));
    }

    let watch = args.last() == Some(&"watch");
    let error = ErrorCode::UnknownOperation;
    if watch {
        let mut failure = Vec::new();
        error.write(&mut failure, "")?;
        send.write_all(&failure).await?;
    }

    let output = child.wait_with_output().await?;
    ensure!(
        lines.next_line().await?.is_none(),
        "Unexpected extra catalog"
    );
    if watch {
        ensure!(!output.status.success());
        ensure!(String::from_utf8_lossy(&output.stderr).contains(&error.to_string()));
    } else {
        ensure!(output.status.success());
    }
    Ok(())
}

#[tokio::test]
async fn api_requests_probe_before_admission_and_issue_one_command() -> Result<()> {
    const INFO: &str = r#"{"op":"server.info"}"#;

    time::timeout(Duration::from_secs(25), async {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let host = endpoint().await?;
        let info = json!({
            "protocol": WORKSPACE_PROTOCOL,
            "epoch": "00000000000000000000000000000001",
            "host_name": null,
            "host_build": {"version": "test"},
        });

        let (child, connection) = start(&host, root, &["request", INFO]).await?;
        let (mut send, mut recv) = connection.accept_bi().await?;
        first_frame(&mut recv, PROBE, &WORKSPACE_PROTOCOL.to_be_bytes()).await?;
        let mut discovery = vec![0];
        frame::write_frame(&mut discovery, PROBE, &serde_json::to_vec(&info)?)?;
        send.write_all(&discovery).await?;

        let mut expected = Vec::new();
        frame::write_frame(&mut expected, COMMAND, INFO.as_bytes())?;
        let mut command = vec![0; expected.len()];
        recv.read_exact(&mut command).await?;
        assert_eq!(command, expected);
        let mut reply = Vec::new();
        frame::write_frame(&mut reply, b'm', &serde_json::to_vec(&info)?)?;
        frame::write_frame(&mut reply, b'x', b"")?;
        send.write_all(&reply).await?;

        let output = child.wait_with_output().await?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let response = json!({"records":[info], "output":[], "code":0});
        assert_eq!(serde_json::from_slice::<Value>(&output.stdout)?, response);
        host.close().await;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn an_older_workspace_requires_admission_on_the_matched_stream() -> Result<()> {
    const INFO: &str = r#"{"op":"server.info"}"#;
    const LEGACY: u16 = 26;

    time::timeout(Duration::from_secs(25), async {
        let home = tempfile::tempdir()?;
        let host = endpoint().await?;
        let info = json!({
            "protocol": LEGACY,
            "epoch": "00000000000000000000000000000001",
            "host_build": {"version": "test"},
        });
        let mut discovery = vec![0];
        frame::write_frame(&mut discovery, PROBE, &serde_json::to_vec(&info)?)?;

        for granted in [false, true] {
            let (child, connection) = start(&host, home.path(), &["request", INFO]).await?;
            let (mut send, mut recv) = connection.accept_bi().await?;
            first_frame(&mut recv, PROBE, &WORKSPACE_PROTOCOL.to_be_bytes()).await?;
            send.write_all(&discovery).await?;
            send.finish()?;

            let (mut send, mut recv) = connection.accept_bi().await?;
            first_frame(&mut recv, PROBE, &LEGACY.to_be_bytes()).await?;
            if granted {
                send.write_all(&discovery).await?;
                let mut expected = Vec::new();
                frame::write_frame(&mut expected, COMMAND, INFO.as_bytes())?;
                let mut command = vec![0; expected.len()];
                recv.read_exact(&mut command).await?;
                assert_eq!(command, expected);

                let mut reply = Vec::new();
                frame::write_frame(&mut reply, b'm', &serde_json::to_vec(&info)?)?;
                frame::write_frame(&mut reply, b'x', &[])?;
                send.write_all(&reply).await?;
            } else {
                send.write_all(&[1]).await?;
                send.finish()?;
            }
            let output = child.wait_with_output().await?;
            assert_eq!(
                output.status.success(),
                granted,
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            if granted {
                assert_eq!(
                    serde_json::from_slice::<Value>(&output.stdout)?,
                    json!({"records":[info], "output":[], "code":0})
                );
            } else {
                assert_eq!(output.stdout, b"");
                assert!(String::from_utf8_lossy(&output.stderr).contains("requested service"));
            }
        }
        host.close().await;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn launch_retries_and_undo_are_scoped_to_the_authenticated_device() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let root = super::private_runtime()?;
        let root = root.path();
        let socket = root.join("tty.sock");
        let mut workspace = Command::new(env!("CARGO_BIN_EXE_kade"))
            .args(["host", "--bare"])
            .env("KADE_SOCKET", &socket)
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_STATE_HOME", root)
            .env("SHELL", "/bin/sh")
            .env("KADE_RESUME", "0")
            .kill_on_drop(true)
            .spawn()?;
        while !socket.exists() {
            ensure!(workspace.try_wait()?.is_none(), "Workspace exited");
            time::sleep(Duration::from_millis(10)).await;
        }

        let left = super::output(super::run(root, "left", &["id"], "").await?)?;
        let right = super::output(super::run(root, "right", &["id"], "").await?)?;
        let publisher =
            super::Publisher::serve(root, &["--allow", &left, "--allow", &right]).await?;
        check_job_receipts(root, &publisher.ticket).await?;
        let ticket = &publisher.ticket;
        let version = launch_and_close(root, ticket, "left", "1").await?;
        launch_and_close(root, ticket, "right", "2").await?;
        let lookup = [
            "api",
            "request",
            r#"{"op":"client.resolve_undo","selector":"latest"}"#,
        ];
        for (device, digit) in [("left", "1"), ("right", "2")] {
            let resolved = super::output(super::run(root, device, &lookup, ticket).await?)?;
            let resolved: Value = serde_json::from_str(&resolved)?;
            let undo =
                json!({"op":"client.undo_close","target":{"resolved":resolved["records"][0]}})
                    .to_string();
            let undo = ["api", "request", &undo];
            let restored = super::output(super::run(root, device, &undo, ticket).await?)?;
            let reply: Value = serde_json::from_str(&restored)?;
            assert_eq!(reply["records"][0]["windows"][0]["id"], digit.repeat(32));
            assert!(
                !super::run(root, device, &lookup, ticket)
                    .await?
                    .status
                    .success()
            );
        }

        check_close_replay(root, ticket, version).await?;
        Ok(())
    })
    .await?
}

async fn check_job_receipts(root: &Path, ticket: &str) -> Result<()> {
    let mut job = json!({
        "op": "terminal.run", "request_id": "1".repeat(32), "cwd": root, "wait": true,
        "argv": ["/bin/sh", "-c", "echo ran >> executions; exit 7"],
    });
    let json = job.to_string();
    let request = ["api", "request", &json];
    let call = |key| super::run(root, key, &request, ticket);
    let (first, simultaneous, other) = tokio::try_join!(call("left"), call("left"), call("right"))?;
    let first = super::output(first)?;
    assert_eq!(first, super::output(simultaneous)?);
    assert_eq!(first, super::output(call("left").await?)?);
    assert_ne!(first, super::output(other)?);
    assert_eq!(serde_json::from_str::<Value>(&first)?["code"], 7);
    job["argv"][2] = json!("echo conflict >> executions");
    let conflict = super::run(root, "left", &["api", "request", &job.to_string()], ticket).await?;
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("different arguments"));
    assert_eq!(fs::read_to_string(root.join("executions"))?, "ran\nran\n");
    Ok(())
}

async fn check_close_replay(root: &Path, ticket: &str, version: CatalogVersion) -> Result<()> {
    let id = close_id();
    let close = json!({"op":"window.close","selection":["1".repeat(32)],"close":id,"at":version});
    let target = json!({"op":"client.undo_close","target":{"selection":id}});
    let close = close.to_string();
    let target = target.to_string();
    let close = ["api", "request", &close];
    let undo = ["api", "request", &target];
    super::output(super::run(root, "left", &close, ticket).await?)?;
    assert!(
        !super::run(root, "right", &close, ticket)
            .await?
            .status
            .success()
    );
    assert!(
        !super::run(root, "right", &undo, ticket)
            .await?
            .status
            .success()
    );
    let first = super::output(super::run(root, "left", &undo, ticket).await?)?;
    assert!(
        !super::run(root, "right", &undo, ticket)
            .await?
            .status
            .success()
    );
    assert_eq!(
        first,
        super::output(super::run(root, "left", &undo, ticket).await?)?
    );
    super::output(super::run(root, "left", &close, ticket).await?)?;
    Ok(())
}

async fn launch_and_close(
    root: &Path,
    ticket: &str,
    device: &str,
    digit: &str,
) -> Result<CatalogVersion> {
    let id = digit.repeat(32);
    let launch = json!({
        "op": "window.launch",
        "request_id": "2".repeat(32),
        "target": {"kind":"new_window", "id":id},
    });
    let placed = super::output(
        super::run(
            root,
            device,
            &["api", "request", &launch.to_string()],
            ticket,
        )
        .await?,
    )?;
    let reply: Value = serde_json::from_str(&placed)?;
    let at: CatalogVersion = serde_json::from_value(reply["records"][0]["version"].clone())?;
    let close = json!({"op":"window.close","selection":[id],"close":close_id(),"at":at});
    super::output(
        super::run(
            root,
            device,
            &["api", "request", &close.to_string()],
            ticket,
        )
        .await?,
    )?;
    Ok(at)
}
