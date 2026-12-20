use crate::fixture::{self, Process};
use crate::undo::set_undo_period;
use anyhow::Result;
use kade_client::{api, update};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::request::{ApiRequest, SessionRequest};
use kade_protocol::api::session::SessionView;
use rusqlite::{Connection, ErrorCode};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

fn desktop(root: &Path) -> Result<Process> {
    let socket = root.join("tty.sock");
    let mut host = Process(
        fixture::cli(&socket)
            .env("SHELL", "/bin/sh")
            .env_remove("KADE_RESUME")
            .args(["host", "--desktop"])
            .spawn()?,
    );
    fixture::wait_for("desktop server", || {
        assert!(host.0.try_wait().unwrap().is_none());
        UnixStream::connect(&socket).ok()
    });
    Ok(host)
}

fn request(root: &Path, message: &Value) -> Result<Value> {
    exchange(root, message, Duration::from_secs(6))
}

fn exchange(root: &Path, message: &Value, timeout: Duration) -> Result<Value> {
    let mut stream = UnixStream::connect(root.join("app.sock"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(&serde_json::to_vec(message)?)?;
    stream.shutdown(Shutdown::Write)?;
    Ok(serde_json::from_reader(stream)?)
}

pub(super) fn check_during_save(root: &Path) -> Result<()> {
    use kade_protocol::update::{ReloadTarget, Request, build};

    let check = Request::Check {
        protocol: WORKSPACE_PROTOCOL,
        build: build(),
    };
    let stop = Request::Stop {
        socket_name: b"tty.sock".to_vec(),
        if_idle: true,
    };
    let reply = |request| {
        exchange(
            root,
            &serde_json::to_value(request)?,
            Duration::from_secs(1),
        )
    };
    assert_eq!(reply(check)?, "Current");
    assert_eq!(reply(stop)?["Busy"]["required"], false);
    let reload = Request::ReloadConfig(ReloadTarget {
        protocol: WORKSPACE_PROTOCOL,
        socket_name: b"tty.sock".to_vec(),
    });
    assert_eq!(reply(reload)?["Config"]["outcome"], "busy");
    Ok(())
}

fn update(protocol: u16) -> Value {
    json!({"Check": {"protocol": protocol, "build": {"version": "other"}}})
}

#[test]
fn only_a_matching_private_request_can_reload_the_host() -> Result<()> {
    let host = fixture::Host::new();
    let before = host.version();
    set_undo_period(host.root(), 12);
    let reload = |protocol| {
        json!({
            "ReloadConfig": { "protocol": protocol, "socket_name": b"tty.sock" },
        })
    };
    let message = reload(WORKSPACE_PROTOCOL);
    assert_eq!(
        request(host.root(), &reload(WORKSPACE_PROTOCOL + 1))?,
        "Failed"
    );
    let mut extra = message.clone();
    extra["ReloadConfig"]["path"] = json!("other.lua");
    request(host.root(), &extra).unwrap_err();

    let mut workspace = fixture::connect(&host.socket);
    workspace.write_all(&serde_json::to_vec(&message)?)?;
    workspace.shutdown(Shutdown::Write)?;
    assert_eq!(host.version(), before);
    let reply = request(host.root(), &message)?;
    assert_eq!(reply["Config"]["generation"], 2);
    assert_eq!(fixture::observe(&host.socket)().0.undo_seconds, 12);
    Ok(())
}

#[test]
fn a_slow_config_read_leaves_the_host_available_and_excludes_other_reloads() -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::process::Command;

    let host = fixture::Host::new();
    let file = host.path("config/kade/config.lua");
    fs::create_dir_all(file.parent().unwrap())?;
    assert!(Command::new("mkfifo").arg(&file).status()?.success());
    let message = json!({
        "ReloadConfig": { "protocol": WORKSPACE_PROTOCOL, "socket_name": b"tty.sock" },
    });
    let mut first = fixture::connect(&host.path("app.sock"));
    first.write_all(&serde_json::to_vec(&message)?)?;
    first.shutdown(Shutdown::Write)?;
    let mut file = fixture::wait_for("host configuration reader", || {
        fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&file)
            .ok()
    });
    let busy = request(host.root(), &message)?;
    assert_eq!(busy["Config"]["outcome"], "busy");
    assert_eq!(fixture::observe(&host.socket)().0.undo_seconds, 60);
    host.run(&["session", "new", "During reload"]);
    file.write_all(b"return {workspace = {undo_seconds = 9}}")?;
    drop(file);
    let applied: Value = serde_json::from_reader(first)?;
    assert_eq!(applied["Config"]["generation"], 2);
    assert_eq!(fixture::observe(&host.socket)().0.undo_seconds, 9);
    Ok(())
}

#[test]
fn a_workspace_client_can_connect_between_parts_of_an_update_check() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let _host = desktop(root)?;
    let mut control = UnixStream::connect(root.join("app.sock"))?;
    control.set_read_timeout(Some(Duration::from_secs(3)))?;
    let check = serde_json::to_vec(&update(WORKSPACE_PROTOCOL))?;
    let (start, end) = check.split_at(check.len() / 2);
    control.write_all(start)?;

    let client = UnixStream::connect(root.join("tty.sock"))?;
    client.set_read_timeout(Some(Duration::from_secs(3)))?;
    api::probe(&mut &client, &mut &client)?;

    control.write_all(end)?;
    control.shutdown(Shutdown::Write)?;
    let reply: Value = serde_json::from_reader(control)?;
    assert_eq!(reply["Busy"]["required"], false);
    Ok(())
}

#[test]
fn a_stalled_or_oversized_management_request_releases_the_channel() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let _host = desktop(root)?;
    for bytes in [b"{".as_slice(), &[b' '; 4097]] {
        let mut stream = UnixStream::connect(root.join("app.sock"))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.write_all(bytes)?;
        assert_eq!(stream.read(&mut [0])?, 0);
        assert!(update::check(root)?.is_none());
    }
    Ok(())
}

fn pending_rename(root: &Path, session: &SessionView) -> Result<UnixStream> {
    let probe = Connection::open(root.join("kade/resume.sqlite3"))?;
    probe.busy_timeout(Duration::ZERO)?;
    let rename = fixture::send(
        &root.join("tty.sock"),
        &ApiRequest::Session(SessionRequest::Rename {
            id: session.id,
            name: "Still running".to_owned(),
        }),
    );
    fixture::wait_for("pending workspace save", || {
        let error = probe.execute_batch("BEGIN IMMEDIATE; ROLLBACK").err()?;
        (error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)).then_some(())
    });
    Ok(rename)
}

#[test]
fn an_update_confirmation_cannot_wait_behind_a_save_and_stop_the_host_later() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let mut host = desktop(root)?;
    let (before, tabs) = fixture::observe(&socket)();
    let confirm = json!({"Confirm":{"epoch":before.version.epoch}});
    let reader = Connection::open(root.join("kade/resume.sqlite3"))?;
    reader.execute_batch("BEGIN; SELECT snapshot FROM workspaces")?;
    let rename = pending_rename(root, &before.sessions[0])?;
    let reply = exchange(root, &confirm, Duration::from_secs(1))?;
    assert_eq!(reply, "Failed");
    let (during, visible) = fixture::observe(&socket)();
    assert_eq!(during.version, before.version);
    assert_eq!(visible, tabs);
    reader.execute_batch("COMMIT")?;
    let changed = fixture::read_records::<SessionView>(rename).unwrap();
    let (after, _) = fixture::observe(&socket)();
    assert_eq!(after.sessions, changed);
    assert_eq!(after.version.epoch, before.version.epoch);
    assert_eq!(request(root, &confirm)?, "Stopped");
    assert!(host.wait("retried confirmation").success());
    Ok(())
}

#[test]
fn a_busy_database_refuses_an_update_and_a_stop_without_losing_the_workspace() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let mut host = desktop(root)?;
    let (before, tabs) = fixture::observe(&socket)();
    let confirm = json!({"Confirm":{"epoch":before.version.epoch}});
    let stop = json!({"Stop":{"socket_name":b"tty.sock","if_idle":false}});
    let reader = Connection::open(root.join("kade/resume.sqlite3"))?;
    reader.execute_batch("BEGIN; SELECT snapshot FROM workspaces")?;
    for message in [&confirm, &stop] {
        assert_eq!(exchange(root, message, Duration::from_secs(1))?, "Failed");
        let (current, visible) = fixture::observe(&socket)();
        assert_eq!(current.version, before.version);
        assert_eq!(visible, tabs);
    }
    let rename = pending_rename(root, &before.sessions[0])?;
    reader.execute_batch("COMMIT")?;
    let changed = fixture::read_records::<SessionView>(rename).unwrap();
    assert_eq!(request(root, &confirm)?, "Stopped");
    assert!(host.wait("confirmation after storage recovery").success());

    let _replacement = desktop(root)?;
    let (after, restored) = fixture::observe(&socket)();
    assert_ne!(after.version.epoch, before.version.epoch);
    assert_eq!(after.sessions, changed);
    assert_eq!(restored, tabs);
    Ok(())
}

#[test]
fn a_restart_requires_confirmation_for_the_same_server_and_recovers_the_layout() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let mut host = desktop(root)?;
    let (before, tabs) = fixture::observe(&socket)();
    assert!(update::check(root)?.is_none());
    let busy = request(root, &update(WORKSPACE_PROTOCOL))?;
    assert_eq!(busy["Busy"]["required"], false);
    assert_eq!(busy["Busy"]["epoch"], before.version.epoch.to_string());
    let required = request(root, &update(WORKSPACE_PROTOCOL + 1))?;
    assert_eq!(required["Busy"]["required"], true);
    let confirm = json!({"Confirm": {"epoch": before.version.epoch}});
    assert_eq!(request(root, &confirm)?, "Stopped");
    assert!(host.wait("confirmed shutdown").success());

    let _replacement = desktop(root)?;
    let (after, restored) = fixture::observe(&socket)();
    assert_ne!(before.version.epoch, after.version.epoch);
    assert_eq!(tabs[0].id, restored[0].id);
    assert_eq!(request(root, &confirm)?, "Failed");
    assert_eq!(
        fixture::observe(&socket)().0.version.epoch,
        after.version.epoch
    );
    Ok(())
}

#[test]
fn an_idle_restart_waits_for_the_last_client_to_disconnect() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let config = root.join("config/kade");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.lua"),
        "return {workspace={undo_seconds=0}}",
    )?;
    let mut host = desktop(root)?;
    let socket = root.join("tty.sock");
    let session: Value = fixture::json(&socket, &["session", "list"]);
    fixture::run(
        &socket,
        &["session", "close", session["id"].as_str().unwrap()],
    );
    assert_eq!(fixture::run(&socket, &["session", "list"]), "");
    let client = UnixStream::connect(&socket)?;
    api::probe(&mut &client, &mut &client)?;
    let check = update(WORKSPACE_PROTOCOL);
    assert_eq!(request(root, &check)?["Busy"]["required"], false);
    drop(client);
    fixture::wait_for("idle restart", || {
        (request(root, &check).unwrap() == "Stopped").then_some(())
    });
    assert!(host.wait("idle shutdown").success());
    Ok(())
}
