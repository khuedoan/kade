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
