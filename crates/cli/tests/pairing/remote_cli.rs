//! Exercise the same CLI commands against two independent workspaces.

use super::{output, private_runtime};
use anyhow::{Context as _, Result, ensure};
use iroh::SecretKey;
use kade_client::api::session_id;
use kade_transport::iroh::address;
use portable_pty::{PtySize, native_pty_system};
use rustix::termios::{self, LocalModes};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use std::{str, thread};
use tokio::io::{AsyncBufReadExt as _, BufReader as AsyncReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::time;

fn cli(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kade"));
    command
        .args(args)
        .current_dir(root)
        .env_remove("KADE_SERVER")
        .env_remove("KADE_BLOCK")
        .env_remove("KADE_TERMINAL")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_DATA_HOME", root)
        .env("XDG_STATE_HOME", root)
        .env("KADE_SOCKET", root.join("tty.sock"))
        .env("KADE_IDENTITY_FILE", root.join("device.key"))
        .env("KADE_HOST_NAME", root.file_name().unwrap())
        .env("KADE_RESUME", "0")
        .env("SHELL", "/bin/sh")
        .kill_on_drop(true);
    command
}

async fn call(root: &Path, args: &[&str]) -> Result<String> {
    output(cli(root, args).output().await?).with_context(|| format!("kade {args:?}"))
}

async fn host(root: &Path) -> Result<Child> {
    let mut host = cli(root, &["host", "--bare"])
        .stderr(Stdio::piped())
        .spawn()?;
    while !root.join("tty.sock").exists() {
        ensure!(host.try_wait()?.is_none(), "Workspace exited");
        time::sleep(Duration::from_millis(10)).await;
    }
    Ok(host)
}

async fn publish(root: &Path, device: &str) -> Result<(Child, String)> {
    let mut peer = cli(
        root,
        &[
            "peer",
            "serve",
            "--direct-only",
            "--session-dir",
            ".",
            "--allow",
            device,
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()?;
    let mut output = AsyncReader::new(peer.stdout.take().context("publisher stdout")?).lines();
    let ticket = output.next_line().await?.context("Missing host address")?;
    Ok((peer, ticket))
}

fn parse(text: &str) -> Result<Value> {
    Ok(serde_json::from_str(text)?)
}

struct Workspaces {
    _root: tempfile::TempDir,
    desk: PathBuf,
    build: PathBuf,
    _local: Child,
    remote: Child,
    _publisher: Child,
    ticket: String,
}

impl Workspaces {
    async fn start() -> Result<Self> {
        let root = private_runtime()?;
        let desk = root.path().join("desk");
        let build = root.path().join("build");
        kade_paths::private_directory(&desk)?;
        kade_paths::private_directory(&build)?;
        let local = host(&desk).await?;
        let remote = host(&build).await?;
        let client = call(&desk, &["peer", "id"]).await?;
        let (publisher, ticket) = publish(&build, &client).await?;
        Ok(Self {
            _root: root,
            desk,
            build,
            _local: local,
            remote,
            _publisher: publisher,
            ticket,
        })
    }
}

#[tokio::test]
async fn remote_events_follow_only_the_selected_hosts_session() -> Result<()> {
    time::timeout(Duration::from_secs(20), async {
        let mut rig = Workspaces::start().await?;
        let remote = parse(&call(&rig.build, &["session", "new", "Build"]).await?)?;
        let local = parse(&call(&rig.desk, &["session", "new", "Build"]).await?)?;
        let id = remote["id"].as_str().context("remote session ID")?;
        let local_id = local["id"].as_str().context("local session ID")?;
        let mut watch = cli(
            &rig.desk,
            &["events", "--server", &rig.ticket, "-s", id, "--json"],
        )
        .stdout(Stdio::piped())
        .spawn()?;
        let mut lines = AsyncReader::new(watch.stdout.take().context("events stdout")?).lines();
        for index in 0.. {
            let name = format!("Local {index}");
            call(&rig.desk, &["session", "rename", local_id, &name]).await?;
            let name = format!("Remote {index}");
            call(&rig.build, &["session", "rename", id, &name]).await?;
            if let Ok(line) = time::timeout(Duration::from_millis(250), lines.next_line()).await {
                let event = parse(&line?.context("event stream closed")?)?;
                assert_eq!(event["kind"], "session_renamed");
                assert_eq!(event["session"], id);
                assert!(event["name"].as_str().unwrap().starts_with("Remote "));
                break;
            }
        }

        rig.remote.kill().await?;
        assert!(watch.wait().await?.success());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn remote_workspace_commands_use_one_selected_host() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let rig = Workspaces::start().await?;
        let desk = &rig.desk;
        let other = &rig.ticket;
        let key = address::public_id(other)?;
        call(desk, &["hosts", "add", "Tower", other]).await?;
        let rows = parse(&call(desk, &["hosts", "--json"]).await?)?;
        assert_eq!(
            rows,
            json!([{"label":"Tower", "key":key, "source":"local"}])
        );
        let checked = parse(&call(desk, &["hosts", "check", &key, "--json"]).await?)?;
        assert_eq!(checked[0]["reachable"], true);

        call(desk, &["session", "new", "Work"]).await?;
        call(desk, &["session", "new", "Work", "-S", "tower"]).await?;
        let local_window = window(desk, &[]).await?;
        let remote_window = window(desk, &["--server", &key]).await?;
        assert_ne!(local_window["id"], remote_window["id"]);
        rename_and_check(desk, &remote_window).await?;
        terminal_commands(desk, &remote_window).await?;
        api_and_lua(desk, other).await?;
        reject_local_misuse(desk).await?;

        call(desk, &["hosts", "edit", &key, "--label", "Studio"]).await?;
        assert!(
            call(desk, &["-S", "Studio", "list"])
                .await?
                .contains("Work")
        );
        let stale = cli(desk, &["-S", "Tower", "ls"]).output().await?;
        assert!(!stale.status.success());
        call(desk, &["hosts", "remove", "STUDIO"]).await?;
        assert_eq!(call(desk, &["hosts", "list", "--json"]).await?, "[]");
        Ok(())
    })
    .await?
}

async fn window(desk: &Path, prefix: &[&str]) -> Result<Value> {
    let mut args = prefix.to_vec();
    args.extend(["window", "new", "--session", "Work", "--", "/bin/sh"]);
    parse(&call(desk, &args).await?)
}

async fn rename_and_check(desk: &Path, window: &Value) -> Result<()> {
    call(
        desk,
        &["-S", "Tower", "window", "rename", "1", "Remote pane"],
    )
    .await?;
    let remote = parse(
        &call(
            desk,
            &["-S", "Tower", "window", "list", "--session", "Work"],
        )
        .await?,
    )?;
    let local = parse(&call(desk, &["window", "list", "--session", "Work"]).await?)?;
    assert_eq!(remote["id"], window["id"]);
    assert_eq!(remote["layout"]["name"], "Remote pane");
    assert_ne!(local["layout"]["name"], "Remote pane");
    Ok(())
}

async fn terminal_commands(desk: &Path, window: &Value) -> Result<()> {
    let block = window["layout"]["blocks"][0].as_str().context("block id")?;
    let process = parse(&call(desk, &["-S", "tower", "block", "inspect", block]).await?)?;
    let name = process["name"].as_str().context("terminal name")?;
    call(desk, &["-S", "tower", "block", "rename", name, "Worker"]).await?;
    let pending = cli(desk, &["-S", "tower", "wait", "--timeout", "0", name])
        .output()
        .await?;
    assert_eq!(pending.status.code(), Some(124), "{pending:?}");
    call(
        desk,
        &[
            "-S",
            "tower",
            "send",
            "--submit",
            name,
            "printf '\\137routed\\n'; exit 9",
        ],
    )
    .await?;
    let waited = cli(desk, &["-S", "tower", "wait", "--timeout", "5s", name])
        .output()
        .await?;
    assert_eq!(waited.status.code(), Some(9), "{waited:?}");
    let capture = call(desk, &["-S", "tower", "capture", name]).await?;
    assert!(
        capture.lines().any(|line| line.trim() == "_routed"),
        "{capture}"
    );

    let job = cli(
        desk,
        &[
            "-S",
            "tower",
            "run",
            "--wait",
            "--",
            "/bin/sh",
            "-c",
            "echo remote; exit 7",
        ],
    )
    .output()
    .await?;
    assert_eq!(job.status.code(), Some(7), "{job:?}");
    let name = str::from_utf8(&job.stdout)?.trim();
    assert_eq!(
        call(desk, &["-S", "tower", "capture", name]).await?,
        "remote"
    );
    Ok(())
}

async fn api_and_lua(desk: &Path, ticket: &str) -> Result<()> {
    let api = ["api", "catalog"];
    let local = parse(&call(desk, &api).await?)?;
    let remote = output(cli(desk, &api).env("KADE_SERVER", "TOWER").output().await?)?;
    let remote = parse(&remote)?;
    assert_eq!(remote["host_name"], "build");
    assert_ne!(remote["epoch"], local["epoch"]);
    let explicit = output(
        cli(desk, &["-S", "local", "api", "catalog"])
            .env("KADE_SERVER", "TOWER")
            .output()
            .await?,
    )?;
    assert_eq!(parse(&explicit)?["epoch"], local["epoch"]);

    let request = r#"{"op":"server.info"}"#;
    let response = parse(&call(desk, &["-S", ticket, "api", "request", request]).await?)?;
    assert_eq!(response["records"][0]["epoch"], remote["epoch"]);
    watch_catalog(desk, &remote["epoch"]).await?;

    let lua = r#"
        assert(kade.whoami().host == "build")
        assert(kade.whoami().block == kade.null)
        assert(kade.events()().epoch == kade.catalog().epoch)
        local event = kade.subscribe()
        local job = kade.run{argv={"/bin/sh", "-c", "echo from-lua; exit 6"}}
        assert(event().kind == "pane_created")
        assert(job:wait(5000) == 6)
        assert(job:output():find("from-lua", 1, true))
        print("remote Lua")
    "#;
    let lua = output(
        cli(desk, &["lua", "-S", "tower", "-e", lua])
            .env("KADE_BLOCK", "invalid on purpose")
            .output()
            .await?,
    )?;
    assert_eq!(lua, "remote Lua");
    Ok(())
}

async fn watch_catalog(desk: &Path, epoch: &Value) -> Result<()> {
    let mut watch = cli(desk, &["api", "watch", "--server", "tower"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut lines = AsyncReader::new(watch.stdout.take().context("watch stdout")?).lines();
    let first = parse(&lines.next_line().await?.context("first watch snapshot")?)?;
    assert_eq!(&first["epoch"], epoch);
    call(desk, &["-S", "tower", "session", "new", "Watched"]).await?;
    let update = parse(&lines.next_line().await?.context("next watch snapshot")?)?;
    let sessions = update["sessions"].as_array().context("session list")?;
    assert!(sessions.iter().any(|session| session["name"] == "Watched"));
    watch.kill().await?;
    Ok(())
}

async fn reject_local_misuse(desk: &Path) -> Result<()> {
    for args in [
        &["-S", "tower", "host", "--bare"][..],
        &["--server", "tower", "server", "check"],
        &["-S", "tower", "peer", "id"],
    ] {
        let result = cli(desk, args).output().await?;
        assert!(!result.status.success());
        assert!(str::from_utf8(&result.stderr)?.contains("requires the local workspace"));
    }
    let result = cli(desk, &["run", "--cwd", "relative", "--", "pwd"])
        .env("KADE_SERVER", "tower")
        .output()
        .await?;
    assert!(!result.status.success());
    assert!(str::from_utf8(&result.stderr)?.contains("absolute working directory"));
    Ok(())
}
