//! Exercise the same CLI commands against two independent workspaces.

mod accounts;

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

#[tokio::test]
async fn creating_a_split_session_uses_the_granted_device() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let rig = Workspaces::start().await?;
        let id = session_id().to_string();
        let layout =
            r#"{"layout":{"split":{"axis":"x","ratio":0.5,"first":{"pane":{}},"second":{"pane":{}}}}}"#;
        let command = ["session", "new", "Remote split", "--id", &id, "--window", layout];
        let remote = ["-S", &rig.ticket].into_iter().chain(command).collect::<Vec<_>>();
        let before = call(&rig.build, &["api", "catalog"]).await?;
        let denied = cli(&rig.desk, &remote)
            .env("KADE_IDENTITY_FILE", rig.desk.join("ungranted.key"))
            .output()
            .await?;
        assert!(!denied.status.success(), "{denied:?}");
        assert!(denied.stdout.is_empty(), "{denied:?}");
        assert_eq!(call(&rig.build, &["api", "catalog"]).await?, before);

        let created = call(&rig.desk, &remote).await?;
        let receipt = parse(&created)?;
        assert_eq!(receipt["id"], id);
        assert_eq!(
            receipt["initial_windows"][0]["additional_terminals"]
                .as_array()
                .context("additional terminals")?
                .len(),
            1
        );
        let catalog = call(&rig.build, &["api", "catalog"]).await?;
        assert_eq!(call(&rig.desk, &remote).await?, created);
        let other_caller = cli(&rig.build, &command).output().await?;
        assert!(!other_caller.status.success(), "{other_caller:?}");
        assert_eq!(call(&rig.build, &["api", "catalog"]).await?, catalog);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn positional_commands_do_not_reach_the_published_workspace() -> Result<()> {
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode};
    use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
    use kade_protocol::api::framing::{CHECKED_COMMAND, COMMAND};
    use kade_protocol::terminal::TERMINAL_SERVICE;
    use kade_protocol::{ErrorCode, Rejection, frame};
    use kade_transport::iroh::Connection;
    use kade_transport::iroh::service::{Protocol, open_service};

    time::timeout(Duration::from_secs(20), async {
        let root = private_runtime()?;
        let root = root.path();
        let _host = host(root).await?;
        let before = call(root, &["api", "catalog"]).await?;
        let epoch = parse(&before)?["epoch"].clone();
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await?;
        let (_publisher, ticket) = publish(root, &endpoint.id().to_string()).await?;
        let connection = Connection::try_from(
            endpoint
                .connect(address::parse_ticket(&ticket)?, Protocol::Workspace.alpn())
                .await?,
        )?;

        let command = json!(["session.create", session_id(), "PRIVATE", []]);
        let checked = json!({
            "protocol": WORKSPACE_PROTOCOL, "epoch": epoch, "command": command
        });
        for (tag, payload) in [(COMMAND, command), (CHECKED_COMMAND, checked)] {
            let mut wire = vec![TERMINAL_SERVICE];
            frame::write_frame(&mut wire, tag, &serde_json::to_vec(&payload)?)?;
            let (mut send, mut recv) = open_service(&connection, &wire).await?;
            send.finish()?;
            let data = recv.read_bounded(frame::FRAME_LIMIT).await?;
            let mut data = data.as_slice();
            let (tag, body) = frame::read_frame(&mut data)?;
            assert_eq!(tag, b'e');
            let rejection = Rejection::decode(&body)?;
            assert_eq!(rejection.code, ErrorCode::InvalidRequest);
            let error = rejection.to_string();
            assert!(error.contains("Expected a JSON object"), "{error}");
            assert!(!error.contains("PRIVATE"), "{error}");
            assert_eq!(data, b"");
        }
        assert_eq!(call(root, &["api", "catalog"]).await?, before);
        endpoint.close().await;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn only_an_admitted_device_can_move_a_live_block() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let rig = Workspaces::start().await?;
        let first = parse(&call(&rig.build, &["window", "new"]).await?)?;
        let second = parse(&call(&rig.build, &["window", "new"]).await?)?;
        let pane = first["layout"]["blocks"][0]
            .as_str()
            .context("source block")?;
        let anchor = second["layout"]["blocks"][0].as_str().context("anchor")?;
        let args = [
            "-S",
            &rig.ticket,
            "block",
            "move",
            pane,
            first["id"].as_str().context("source")?,
            second["id"].as_str().context("destination")?,
            "up",
            "--anchor",
            anchor,
            "--percent",
            "35",
        ];
        let before = call(&rig.build, &["api", "catalog"]).await?;
        let denied = cli(&rig.desk, &args)
            .env("KADE_IDENTITY_FILE", rig.desk.join("ungranted.key"))
            .output()
            .await?;
        assert!(!denied.status.success(), "{denied:?}");
        assert!(denied.stdout.is_empty(), "{denied:?}");
        assert_eq!(call(&rig.build, &["api", "catalog"]).await?, before);

        let receipt = parse(&call(&rig.desk, &args).await?)?;
        assert_eq!(receipt["terminal"]["process"]["block"], pane);
        assert_eq!(receipt["id"], second["id"]);
        assert_eq!(receipt["layout"]["tree"]["r"], 0.35);
        let saved = parse(&call(&rig.build, &["window", "list"]).await?)?;
        assert_eq!(saved["layout"], receipt["layout"]);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn remote_undo_resolves_only_the_authenticated_devices_close() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let rig = Workspaces::start().await?;
        let desk = &rig.desk;
        let ticket = &rig.ticket;
        let local = parse(&call(&rig.build, &["window", "new"]).await?)?;
        let remote = parse(&call(desk, &["-S", ticket, "window", "new"]).await?)?;
        let local = local["id"].as_str().context("local window ID")?;
        let remote = remote["id"].as_str().context("remote window ID")?;
        call(&rig.build, &["window", "close", local]).await?;
        call(desk, &["-S", ticket, "window", "close", remote]).await?;

        let lookup = json!({"op":"client.resolve_undo","selector":{"window":remote}}).to_string();
        let selection = parse(&call(desk, &["-S", ticket, "api", "request", &lookup]).await?)?;
        let undo = json!({"op":"client.undo_close","target":{"resolved":selection["records"][0]}})
            .to_string();
        for denied in [
            cli(&rig.build, &["api", "request", &undo]).output().await?,
            cli(desk, &["-S", ticket, "window", "undo", local])
                .output()
                .await?,
        ] {
            assert!(!denied.status.success(), "{denied:?}");
            assert!(denied.stdout.is_empty(), "{denied:?}");
        }

        let restored = parse(&call(desk, &["-S", ticket, "window", "undo", remote]).await?)?;
        assert_eq!(restored["windows"][0]["id"], remote);
        let replay = parse(&call(desk, &["-S", ticket, "api", "request", &undo]).await?)?;
        assert_eq!(replay["records"][0], restored);
        call(desk, &["-S", ticket, "window", "close", remote]).await?;
        let stale = cli(desk, &["-S", ticket, "api", "request", &undo])
            .output()
            .await?;
        assert!(!stale.status.success(), "{stale:?}");
        let latest = parse(&call(desk, &["-S", ticket, "undo"]).await?)?;
        assert_eq!(latest["windows"][0]["id"], remote);
        let idle = cli(desk, &["-S", ticket, "undo"]).output().await?;
        assert!(!idle.status.success(), "{idle:?}");
        let local_restore = parse(&call(&rig.build, &["undo"]).await?)?;
        assert_eq!(local_restore["windows"][0]["id"], local);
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

#[tokio::test]
async fn host_directory_applies_shared_edits_and_rejects_conflicts() -> Result<()> {
    time::timeout(Duration::from_secs(40), async {
        let rig = Workspaces::start().await?;
        let desk = &rig.desk;
        let hosts = desk.join("kade/hosts");
        kade_paths::private_directory(&hosts)?;
        kade_paths::replace_private(&hosts.join("home"), |file| {
            file.write_all(rig.ticket.as_bytes())
        })?;
        let target = SecretKey::generate().public().to_string();
        let local = SecretKey::generate().public().to_string();
        call(desk, &["hosts", "add", "--local", "Laptop", &local]).await?;
        let duplicate = cli(desk, &["hosts", "add", "LAPTOP", &target])
            .output()
            .await?;
        assert!(!duplicate.status.success());
        call(desk, &["hosts", "add", "Lab", &target]).await?;
        let queued = cli(desk, &["hosts", "edit", "lab", "--label", "Studio"])
            .env("KADE_IDENTITY_FILE", desk.join("ungranted.key"))
            .output()
            .await?;
        assert!(queued.status.success(), "{queued:?}");
        assert!(str::from_utf8(&queued.stderr)?.contains("Saved the change on this device"));
        assert_eq!(
            shared_hosts(desk, &rig.ticket).await?,
            json!([{"id":target,"name":"Lab"}])
        );
        assert!(call(desk, &["hosts", "list"]).await?.contains("Studio"));
        let incompatible = cli(desk, &["hosts", "edit", "Studio", "--endpoint", &local])
            .output()
            .await?;
        assert!(!incompatible.status.success());
        let shared = shared_hosts(desk, &rig.ticket).await?;
        assert_eq!(shared, json!([{"id":target,"name":"Studio"}]));
        let list = parse(&call(desk, &["hosts", "list", "--json"]).await?)?;
        assert_eq!(
            list,
            json!([
                {"label":"Laptop", "key":local, "source":"local"},
                {"label":"Studio", "key":target, "source":"shared"},
            ])
        );
        call(desk, &["hosts", "remove", &target]).await?;
        assert_eq!(shared_hosts(desk, &rig.ticket).await?, json!([]));
        assert!(call(desk, &["hosts", "list"]).await?.contains("Laptop"));
        Ok(())
    })
    .await?
}

async fn shared_hosts(desk: &Path, ticket: &str) -> Result<Value> {
    let mut command = cli(desk, &["peer", "shared", r#"{"op":"hosts"}"#]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let response = output(super::with_input(command, ticket).await?)?;
    Ok(parse(&response)?["value"].clone())
}

#[tokio::test]
async fn remote_tty_attaches_and_detaches_from_a_live_shell() -> Result<()> {
    time::timeout(Duration::from_secs(30), async {
        let rig = Workspaces::start().await?;
        let desk = &rig.desk;
        let unix = format!("unix://{}", rig.build.join("tty.sock").display());
        call(desk, &["-S", &unix, "session", "new", "Work"]).await?;
        let window = window(desk, &["-S", &rig.ticket]).await?;
        let block = window["layout"]["blocks"][0].as_str().context("block id")?;
        let pty = native_pty_system().openpty(PtySize {
            rows: 22,
            cols: 87,
            ..PtySize::default()
        })?;
        let tty = File::options()
            .read(true)
            .write(true)
            .open(pty.master.tty_name().context("PTY name")?)?;
        let mut attach = cli(desk, &["-S", &rig.ticket, "tty", block])
            .stdin(tty.try_clone()?)
            .stdout(tty.try_clone()?)
            .stderr(Stdio::piped())
            .spawn()?;
        while termios::tcgetattr(&tty)?
            .local_modes
            .contains(LocalModes::ICANON)
        {
            ensure!(
                attach.try_wait()?.is_none(),
                "TTY exited before it entered raw mode"
            );
            time::sleep(Duration::from_millis(10)).await;
        }
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let read = pty.master.try_clone_reader()?;
        thread::spawn(move || {
            for line in BufReader::new(read).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut writer = pty.master.take_writer()?;
        writer.write_all(b"printf '\\137tty\\n'; stty size\r")?;
        expect_line(&mut receiver, "_tty").await?;
        expect_line(&mut receiver, "22 87").await?;
        writer.write_all(b"\x1d")?;
        output(attach.wait_with_output().await?)?;
        assert!(
            termios::tcgetattr(&tty)?
                .local_modes
                .contains(LocalModes::ICANON)
        );
        assert!(
            call(desk, &["-S", &rig.ticket, "capture", block])
                .await?
                .contains("_tty")
        );
        Ok(())
    })
    .await?
}

async fn expect_line(receiver: &mut mpsc::UnboundedReceiver<String>, expected: &str) -> Result<()> {
    while let Some(line) = receiver.recv().await {
        if line.rsplit('\r').next() == Some(expected) {
            return Ok(());
        }
    }
    anyhow::bail!("Terminal closed before printing {expected}")
}

#[tokio::test]
async fn copy_uses_the_selected_host_for_unnamed_endpoints() -> Result<()> {
    time::timeout(Duration::from_secs(35), async {
        let rig = Workspaces::start().await?;
        let desk = &rig.desk;
        let from = rig.build.join("original");
        fs::write(&from, b"remote")?;
        let source = format!(":{}", from.display());
        call(desk, &["hosts", "add", "Build", &rig.ticket, "--local"]).await?;
        let mut download = cli(desk, &["-S", "build", "cp", &source, "download"]);
        download.env("KADE_SERVER", "unknown");
        output(download.output().await?)?;
        assert_eq!(fs::read(desk.join("download"))?, b"remote");

        let upload = cli(desk, &["cp", "download", ":"])
            .env("KADE_SERVER", "Build")
            .output()
            .await?;
        let path = PathBuf::from(output(upload)?);
        assert!(path.canonicalize()?.starts_with(rig.build.canonicalize()?));
        assert_eq!(fs::read(path)?, b"remote");

        let named = format!("BUILD{source}");
        let explicit = cli(desk, &["cp", &named, "explicit"])
            .env("KADE_SERVER", "unknown")
            .output()
            .await?;
        output(explicit)?;
        assert_eq!(fs::read(desk.join("explicit"))?, b"remote");

        let script = format!("kade.cp('{source}', 'from-script')");
        call(desk, &["-S", "Build", "lua", "-e", &script]).await?;
        assert_eq!(fs::read(desk.join("from-script"))?, b"remote");
        let denied = cli(desk, &["cp", "-S", "Build", &source, "denied"])
            .env("KADE_IDENTITY_FILE", desk.join("another-device"))
            .output()
            .await?;
        assert!(!denied.status.success(), "{denied:?}");
        assert!(!desk.join("denied").exists());
        Ok(())
    })
    .await?
}
