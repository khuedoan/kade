use super::{block, rejected};
use crate::fixture::{self, Process};
use kade_client::api::request_id;
use kade_protocol::api::block::service::TunnelEndpoint;
use kade_protocol::api::block::{BlockDescriptor, MAX_SERVICES, ServiceSpec};
use kade_protocol::api::catalog::Catalog;
use kade_protocol::api::framing::{self, PUBLISHED_PEER};
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowView;
use kade_protocol::{BlockId, SessionId, frame};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::num::NonZeroU16;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::slice::from_ref;
use std::time::Duration;

fn listen(socket: &Path, session: Option<&str>) -> BlockDescriptor {
    let mut args = vec!["block", "new", "--kind", "listen-tunnel"];
    args.extend(session);
    fixture::json(socket, &args)
}

fn endpoint(socket: &Path, block: BlockId) -> NonZeroU16 {
    let endpoint: TunnelEndpoint =
        fixture::json(socket, &["block", "call", &block.to_string(), "endpoint"]);
    endpoint.port
}

const fn address(port: NonZeroU16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port.get())
}

fn stream(socket: &Path, block: BlockId, channel: &str) -> Process {
    Process(
        fixture::cli(socket)
            .args(["block", "stream", &block.to_string(), channel])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

fn exchange(mut client: Process, mut peer: TcpStream) {
    peer.set_nonblocking(false).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    client.0.stdin.take().unwrap().write_all(b"hello").unwrap();
    let mut request = Vec::new();
    peer.read_to_end(&mut request).unwrap();
    assert_eq!(request, b"hello");

    peer.write_all(b"response").unwrap();
    peer.shutdown(Shutdown::Write).unwrap();
    assert!(client.wait("tunnel stream to relay the response").success());
    let mut response = Vec::new();
    client
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut response)
        .unwrap();
    assert_eq!(response, b"response");
}

#[test]
fn local_tunnels_keep_their_ids_ports_and_new_session_across_restarts() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(&socket, &["session", "new", "Work"]);
    let next: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Next"]);

    let listener = listen(&socket, Some("Work"));
    let listen_port = endpoint(&socket, listener.block);
    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    target.set_nonblocking(true).unwrap();
    let dial_port: NonZeroU16 = target.local_addr().unwrap().port().try_into().unwrap();
    let dial: BlockDescriptor = fixture::json(
        &socket,
        &[
            "block",
            "new",
            "Work",
            "--kind",
            "dial-tunnel",
            "--port",
            &dial_port.to_string(),
        ],
    );

    exchange(
        stream(&socket, listener.block, "accept"),
        TcpStream::connect(address(listen_port)).unwrap(),
    );
    for tunnel in [listener.block, dial.block] {
        fixture::run(&socket, &["block", "assign", &tunnel.to_string(), "Next"]);
    }
    host.crash();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let check_restored = || {
        let listing = fixture::run(&socket, &["block", "list", "--session", "Next"]);
        let blocks: Vec<BlockDescriptor> = listing
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for (created, port) in [(&listener, listen_port), (&dial, dial_port)] {
            let saved = blocks
                .iter()
                .find(|entry| entry.block == created.block)
                .unwrap();
            assert_eq!(saved.session, Some(next.id));
            assert_eq!(saved.metadata, created.metadata);
            assert_eq!(endpoint(&socket, saved.block), port);
        }
    };
    check_restored();
    host.stop();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    check_restored();
    exchange(
        stream(&socket, listener.block, "accept"),
        TcpStream::connect(address(listen_port)).unwrap(),
    );
    let client = stream(&socket, dial.block, "connect");
    let peer = fixture::wait_for("dial tunnel to connect", || match target.accept() {
        Ok((peer, _)) => Some(peer),
        Err(error) if error.kind() == ErrorKind::WouldBlock => None,
        Err(error) => panic!("Cannot accept dial tunnel connection: {error}"),
    });
    exchange(client, peer);
}

#[test]
fn session_close_and_undo_save_the_listener_membership() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let work: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let listener = listen(&socket, Some("Work"));
    let id = listener.block.to_string();
    let port = endpoint(&socket, listener.block);

    fixture::run(&socket, &["session", "close", "Work"]);
    assert!(block(&socket, &id).is_none());
    fixture::run(&socket, &["undo"]);
    host.crash();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(block(&socket, &id).unwrap()["session"], work.id.to_string());
    assert_eq!(endpoint(&socket, listener.block), port);
    fixture::run(&socket, &["session", "close", "Work"]);
    host.crash();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    assert!(block(&socket, &id).is_none());
    drop(TcpListener::bind(address(port)).expect("closed session released its port"));
    rejected(&socket, &["undo"]);
}

fn database(root: &Path) -> Connection {
    Connection::open(root.join("kade/resume.sqlite3")).unwrap()
}

fn snapshot(db: &Connection) -> String {
    db.query_row("SELECT snapshot FROM workspaces", [], |row| row.get(0))
        .unwrap()
}

fn write_snapshot(db: &Connection, saved: &Value) {
    db.execute("UPDATE workspaces SET snapshot = ?1", [saved.to_string()])
        .unwrap();
}

fn saved_tunnels(db: &Connection) -> Value {
    let text: String = db
        .query_row("SELECT snapshot FROM workspace_tunnels", [], |row| {
            row.get(0)
        })
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn write_tunnels(db: &Connection, saved: &Value) {
    db.execute(
        "UPDATE workspace_tunnels SET snapshot = ?1",
        [saved.to_string()],
    )
    .unwrap();
}

fn host_command(socket: &Path) -> Command {
    let mut command = fixture::cli(socket);
    command
        .env_remove("KADE_RESUME")
        .env_remove("KADE_PROVIDERS")
        .env_remove("BASH_ENV")
        .env("SHELL", "/bin/sh")
        .env("ENV", "/dev/null");
    command
}

fn failed_start(socket: &Path) -> String {
    let mut host = Process(
        host_command(socket)
            .args(["host", "--bare"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert!(!host.wait("restore to fail").success());
    let mut error = String::new();
    host.0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    UnixStream::connect(socket).expect_err("failed restore left no host socket");
    error
}

fn assert_unavailable(socket: &Path, block: BlockId, port: NonZeroU16) {
    assert_eq!(endpoint(socket, block), port);
    let output = fixture::cli(socket)
        .args(["block", "stream", &block.to_string(), "accept"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout.as_slice(), b"");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains(&format!("listener {block} on {}", address(port))),
        "{error}"
    );
    assert!(error.contains("Address already in use"), "{error}");
}

#[test]
fn an_occupied_saved_listener_keeps_its_endpoint_until_a_later_restart() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(&socket, &["session", "new", "Work"]);
    let next: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Next"]);
    let window: WindowView = fixture::json(&socket, &["window", "new", "--session", "Next"]);
    let busy = listen(&socket, Some("Work"));
    let open = listen(&socket, None);
    let busy_port = endpoint(&socket, busy.block);
    let open_port = endpoint(&socket, open.block);
    host.stop();

    let occupant = TcpListener::bind(address(busy_port)).unwrap();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let id = busy.block.to_string();
    let restored: BlockDescriptor = fixture::json(&socket, &["block", "inspect", &id]);
    assert_eq!(restored, busy);
    assert_unavailable(&socket, busy.block, busy_port);
    occupant.set_nonblocking(true).unwrap();
    assert_eq!(occupant.accept().unwrap_err().kind(), ErrorKind::WouldBlock);

    let catalog: Catalog = fixture::json(&socket, &["api", "catalog"]);
    let terminal = catalog.terminal(window.layout.blocks[0]).unwrap();
    fixture::run(
        &socket,
        &[
            "send",
            "--submit",
            &terminal.name,
            r"printf 'restored-%s\n' shell",
        ],
    );
    fixture::wait_for("the unrelated shell to run input", || {
        fixture::run(&socket, &["capture", &terminal.name])
            .contains("restored-shell")
            .then_some(())
    });
    assert_eq!(endpoint(&socket, open.block), open_port);
    drop(TcpStream::connect(address(open_port)).expect("the other listener bound its port"));

    fixture::run(&socket, &["block", "assign", &id, "Next"]);
    fixture::run(&socket, &["session", "close", "Next"]);
    assert!(block(&socket, &id).is_none());
    rejected(&socket, &["block", "stream", &id, "accept"]);
    rejected(&socket, &["block", "assign", &id, "Work"]);
    rejected(&socket, &["block", "close", &id]);
    fixture::run(&socket, &["undo"]);
    assert_unavailable(&socket, busy.block, busy_port);
    host.crash();

    let mut host = fixture::ready_host(
        host_command(&socket)
            .env("RUST_LOG", "warn")
            .stderr(Stdio::piped()),
        &socket,
    );
    let assigned: BlockDescriptor = fixture::json(&socket, &["block", "inspect", &id]);
    assert_eq!(
        assigned,
        BlockDescriptor {
            session: Some(next.id),
            ..busy
        }
    );
    assert_unavailable(&socket, busy.block, busy_port);
    host.stop();
    let mut warning = String::new();
    host.0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut warning)
        .unwrap();
    assert!(
        warning.contains(&format!("listener {id} on {}", address(busy_port))),
        "{warning}"
    );
    assert!(warning.contains("Address already in use"), "{warning}");
    drop(occupant);

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    let recovered: BlockDescriptor = fixture::json(&socket, &["block", "inspect", &id]);
    assert_eq!(recovered, assigned);
    assert_eq!(endpoint(&socket, busy.block), busy_port);
    exchange(
        stream(&socket, busy.block, "accept"),
        TcpStream::connect(address(busy_port)).unwrap(),
    );
}

#[test]
fn removing_unavailable_listeners_releases_their_saved_ports() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(&socket, &["session", "new", "Work"]);
    let closed_with_session = listen(&socket, Some("Work"));
    let removed_directly = listen(&socket, None);
    let session_port = endpoint(&socket, closed_with_session.block);
    let removed_port = endpoint(&socket, removed_directly.block);
    host.stop();

    let hold_session = TcpListener::bind(address(session_port)).unwrap();
    let hold_removed = TcpListener::bind(address(removed_port)).unwrap();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let session_id = closed_with_session.block.to_string();
    let removed_id = removed_directly.block.to_string();
    let requested_port = removed_port.to_string();
    let create = [
        "block",
        "new",
        "--kind",
        "listen-tunnel",
        "--port",
        &requested_port,
    ];

    drop(hold_removed);
    rejected(&socket, &create);
    assert_unavailable(&socket, removed_directly.block, removed_port);
    fixture::run(&socket, &["block", "close", &removed_id]);
    let replacement: BlockDescriptor = fixture::json(&socket, &create);
    assert_ne!(replacement.block, removed_directly.block);
    assert_eq!(endpoint(&socket, replacement.block), removed_port);

    fixture::run(&socket, &["session", "close", "Work"]);
    drop(hold_session);
    rejected(
        &socket,
        &[
            "block",
            "new",
            "--kind",
            "listen-tunnel",
            "--port",
            &session_port.to_string(),
        ],
    );
    host.crash();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    assert!(block(&socket, &session_id).is_none());
    assert!(block(&socket, &removed_id).is_none());
    assert_eq!(endpoint(&socket, replacement.block), removed_port);
    drop(TcpListener::bind(address(session_port)).expect("closed session left the port free"));
}

#[test]
fn failed_service_saves_leave_the_catalog_ports_and_request_retry_consistent() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let work: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let db = database(runtime.path());
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .try_into()
        .unwrap();
    let create = ApiRequest::Block(BlockRequest::Create {
        request_id: request_id(),
        session: None,
        provider: ServiceSpec::ListenTunnel { port: Some(port) },
    });
    let create_listener =
        || fixture::read_records::<BlockDescriptor>(fixture::send(&socket, &create));
    let inject_fault = || {
        db.execute_batch(
            "CREATE TRIGGER fail_workspace_write BEFORE UPDATE ON workspaces
             BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
        )
        .unwrap();
    };
    let clear_fault = || {
        db.execute_batch("DROP TRIGGER fail_workspace_write")
            .unwrap();
    };
    let catalog = || fixture::json::<Value>(&socket, &["api", "catalog"]);

    let before = catalog();
    let saved = snapshot(&db);
    inject_fault();
    create_listener().expect_err("listener creation failed to save");
    assert_eq!(catalog(), before);
    assert_eq!(snapshot(&db), saved);
    drop(TcpListener::bind(address(port)).expect("failed create released its port"));

    clear_fault();
    let [created] = create_listener().unwrap().try_into().expect("one listener");
    assert_eq!(create_listener().unwrap().as_slice(), from_ref(&created));
    let id = created.block.to_string();

    let before = catalog();
    let saved = snapshot(&db);
    inject_fault();
    rejected(&socket, &["block", "assign", &id, "Work"]);
    rejected(&socket, &["block", "close", &id]);
    assert_eq!(catalog(), before);
    assert_eq!(snapshot(&db), saved);
    assert_eq!(
        TcpListener::bind(address(port)).unwrap_err().kind(),
        ErrorKind::AddrInUse
    );

    clear_fault();
    fixture::run(&socket, &["block", "assign", &id, "Work"]);
    assert_eq!(block(&socket, &id).unwrap()["session"], work.id.to_string());
    inject_fault();
    rejected(&socket, &["session", "close", "Work"]);
    assert_eq!(block(&socket, &id).unwrap()["session"], work.id.to_string());

    clear_fault();
    fixture::run(&socket, &["session", "close", "Work"]);
    inject_fault();
    rejected(&socket, &["undo"]);
    assert!(block(&socket, &id).is_none());
    clear_fault();
    fixture::run(&socket, &["undo"]);

    fixture::run(&socket, &["block", "close", &id]);
    drop(TcpListener::bind(address(port)).expect("closed listener released its port"));
    host.crash();
    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    assert!(block(&socket, &id).is_none());
}

#[test]
fn version_seven_workspaces_still_restore() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let work: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    fixture::run(&socket, &["window", "new", "--session", "Work"]);
    let windows = fixture::run(&socket, &["window", "list"]);
    host.stop();

    let db = database(runtime.path());
    let saved: Value = serde_json::from_str(&snapshot(&db)).unwrap();
    assert_eq!(saved["version"], 7);
    assert!(saved.get("tunnels").is_none());
    db.execute("DROP TABLE workspace_tunnels", []).unwrap();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    let catalog: Catalog = fixture::json(&socket, &["api", "catalog"]);
    assert!(catalog.sessions.contains(&work.into_session()));
    assert_eq!(fixture::run(&socket, &["window", "list"]), windows);
}

#[test]
fn inline_tunnels_migrate_without_changing_the_listener_or_the_layout() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(&socket, &["session", "new", "Work"]);
    let listener = listen(&socket, Some("Work"));
    let port = endpoint(&socket, listener.block);
    host.stop();

    let db = database(runtime.path());
    let layout: Value = serde_json::from_str(&snapshot(&db)).unwrap();
    let tunnels = saved_tunnels(&db);
    let mut inline = layout.clone();
    inline["version"] = json!(8);
    inline["tunnels"] = tunnels["tunnels"].clone();
    write_snapshot(&db, &inline);
    let error = failed_start(&socket);
    assert!(error.contains("Invalid saved tunnel list"), "{error}");
    db.execute("DELETE FROM workspace_tunnels", []).unwrap();

    let mut stale = inline.clone();
    stale["tunnels"][0]["session"] = json!("11111111111111111111111111111111");
    write_snapshot(&db, &stale);
    let error = failed_start(&socket);
    assert!(error.contains("Invalid saved tunnel owner"), "{error}");
    assert_eq!(snapshot(&db), stale.to_string());

    write_snapshot(&db, &inline);
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(endpoint(&socket, listener.block), port);
    host.stop();
    let restored: Value = serde_json::from_str(&snapshot(&db)).unwrap();
    assert_eq!(restored, layout);
    assert_eq!(saved_tunnels(&db), tunnels);
}

#[test]
fn a_previous_host_can_rename_or_replace_a_session_without_reassigning_its_tunnel() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let work: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let listener = listen(&socket, Some("Work"));
    let port = endpoint(&socket, listener.block);
    host.stop();

    let db = database(runtime.path());
    let mut layout: Value = serde_json::from_str(&snapshot(&db)).unwrap();
    assert_eq!(layout["version"], 7);
    assert!(layout.get("tunnels").is_none());
    assert_eq!(layout["sessions"][0]["id"], json!(work.id));
    layout["sessions"][0]["name"] = json!("Renamed");
    write_snapshot(&db, &layout);
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(endpoint(&socket, listener.block), port);
    host.stop();

    layout["sessions"][0]["id"] = json!("11111111111111111111111111111111");
    write_snapshot(&db, &layout);
    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    assert!(block(&socket, &listener.block.to_string()).is_none());
    drop(TcpListener::bind(address(port)).expect("removed session released its port"));
    let count: i64 = db
        .query_row("SELECT count(*) FROM workspace_tunnels", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn malformed_tunnels_are_rejected_without_changing_saved_data() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(&socket, &["window", "new"]);
    let listener = listen(&socket, None);
    let port = endpoint(&socket, listener.block);
    host.stop();

    let db = database(runtime.path());
    let original = snapshot(&db);
    let saved: Value = serde_json::from_str(&original).unwrap();
    let tunnels = saved_tunnels(&db);
    let listener = tunnels["tunnels"][0].clone();
    let mut duplicate_block = listener.clone();
    duplicate_block["block_id"] = saved["shells"][0]["block_id"].clone();
    let mut duplicate_port = listener.clone();
    duplicate_port["block_id"] = json!("11111111111111111111111111111111");
    let mut missing_owner = listener.clone();
    missing_owner["session"] = json!("11111111111111111111111111111111");
    let mut zero_port = listener.clone();
    zero_port["tunnel"]["port"] = json!(0);
    let mut program = listener.clone();
    program["tunnel"] = json!({"kind": "external", "name": "test-checker"});
    let mut extra_field = listener.clone();
    extra_field["tunnel"]["address"] = json!("0.0.0.0");

    for (bad_tunnels, error) in [
        (json!([duplicate_block]), "Duplicate saved block ID"),
        (
            json!([listener, duplicate_port]),
            "Duplicate saved listener port",
        ),
        (json!([missing_owner]), "Invalid saved tunnel owner"),
        (
            json!(vec![listener.clone(); MAX_SERVICES + 1]),
            "Too many saved tunnels",
        ),
        (json!([zero_port]), "Cannot read the saved workspace"),
        (json!([program]), "Cannot read the saved workspace"),
        (json!([extra_field]), "Cannot read the saved workspace"),
        (Value::Null, "Cannot read the saved workspace"),
    ] {
        let mut invalid = tunnels.clone();
        invalid["tunnels"] = bad_tunnels;
        write_tunnels(&db, &invalid);
        let diagnostic = failed_start(&socket);
        assert!(diagnostic.contains(error), "{diagnostic}");
        assert_eq!(snapshot(&db), original);
        assert_eq!(saved_tunnels(&db), invalid);
        drop(TcpListener::bind(address(port)).expect("malformed state cannot bind a port"));
    }

    write_tunnels(&db, &tunnels);
    let mut invalid = saved;
    invalid["windows"][0]["layout"]["blocks"][0] = listener["block_id"].clone();
    write_snapshot(&db, &invalid);
    let diagnostic = failed_start(&socket);
    assert!(diagnostic.contains("missing block"), "{diagnostic}");
    assert_eq!(snapshot(&db), invalid.to_string());
}

fn create_for_device(
    socket: &Path,
    session: SessionId,
    provider: ServiceSpec<Option<NonZeroU16>>,
    granted_port: NonZeroU16,
) -> BlockDescriptor {
    let grant = json!({"id": vec![21; 32], "forward": [granted_port], "reverse": [granted_port]});
    let mut stream =
        fixture::open_stream(socket, PUBLISHED_PEER, &serde_json::to_vec(&grant).unwrap());
    framing::write_command(
        &mut stream,
        &ApiRequest::Block(BlockRequest::Create {
            request_id: request_id(),
            session: Some(session),
            provider,
        }),
    )
    .unwrap();
    let (tag, body) = frame::read_frame(&mut stream).unwrap();
    assert_eq!(tag, b't');
    serde_json::from_slice(&body).unwrap()
}

#[test]
fn recovery_does_not_reopen_paths_plugins_or_device_tunnels() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let files = root.join("files");
    fs::create_dir(&files).unwrap();
    let executable = root.join("provider");
    let marker = root.join("provider-ran");
    fixture::write_executable(
        &executable,
        &format!("#!/bin/sh\n: > '{}'\n", marker.display()),
    );
    let manifest = root.join("providers.json");
    fs::write(
        &manifest,
        json!({
            "version": 1,
            "providers": [{
                "name": "test-checker",
                "executable": executable,
                "methods": {"status": {"args": {}, "result": {}}},
            }],
        })
        .to_string(),
    )
    .unwrap();

    let start = || {
        fixture::ready_host(
            host_command(&socket).env("KADE_PROVIDERS", &manifest),
            &socket,
        )
    };
    let mut host = start();
    let work: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let local_files: BlockDescriptor = fixture::json(
        &socket,
        &[
            "block",
            "new",
            "Work",
            "--kind",
            "filesystem",
            "--root",
            files.to_str().unwrap(),
        ],
    );
    let plugin: BlockDescriptor =
        fixture::json(&socket, &["block", "new", "Work", "--kind", "test-checker"]);
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .try_into()
        .unwrap();
    let create = |provider| create_for_device(&socket, work.id, provider, port);
    let remote_files = create(ServiceSpec::Filesystem {
        root: files.to_str().unwrap().into(),
    });
    let remote_listener = create(ServiceSpec::ListenTunnel { port: Some(port) });
    let remote_dial = create(ServiceSpec::DialTunnel { port });
    fixture::run(
        &socket,
        &["block", "assign", &remote_listener.block.to_string()],
    );
    let local_listener = listen(&socket, Some("Work"));
    host.stop();

    fs::rename(&files, root.join("old-files")).unwrap();
    fs::create_dir(&files).unwrap();
    let _host = start();
    assert!(block(&socket, &local_listener.block.to_string()).is_some());
    for service in [
        local_files,
        plugin,
        remote_files,
        remote_listener,
        remote_dial,
    ] {
        assert!(block(&socket, &service.block.to_string()).is_none());
    }
    drop(TcpListener::bind(address(port)).expect("device port stayed free"));
    assert!(!marker.exists());
}
