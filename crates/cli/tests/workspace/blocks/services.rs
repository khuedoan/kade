use super::{block, rejected};
use crate::fixture::{self, Host};
use kade_client::api::{open_tunnel, request_id};
use kade_protocol::api::block::service::{FilesystemList, FilesystemStat, TunnelEndpoint};
use kade_protocol::api::block::{BlockDescriptor, BlockMetadata, BlockStream, ServiceSpec};
use kade_protocol::api::request::{ApiRequest, BlockRequest, ServerRequest};
use kade_protocol::api::server::ServerStatus;
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::frame;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn status(host: &Host) -> ServerStatus {
    let mut link = fixture::send(&host.socket, &ApiRequest::Server(ServerRequest::Status));
    let (tag, record) = frame::read_frame(&mut link).unwrap();
    assert_eq!(tag, b'm');
    serde_json::from_slice(&record).unwrap()
}

#[test]
fn a_filesystem_keeps_its_root_across_moves_and_session_undo() {
    let host = Host::new();
    let a: SessionCreateReceipt = host.json(&["session", "new", "A"]);
    let b: SessionCreateReceipt = host.json(&["session", "new", "B"]);
    let path = host.path("src");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("note"), b"hello").unwrap();
    fs::write(host.path("outside"), b"other").unwrap();
    symlink("../outside", path.join("link")).unwrap();
    let before = status(&host);
    let created: BlockDescriptor = host.json(&[
        "block",
        "new",
        "A",
        "--kind",
        "filesystem",
        "--root",
        path.to_str().unwrap(),
    ]);
    let id = created.block.to_string();
    assert_eq!(created.session, Some(a.id));
    let current = status(&host);
    assert_eq!(current.services, 1);
    assert_eq!(current.version.revision, before.version.revision + 1);
    assert_eq!(current.terminals, before.terminals);
    assert_eq!(current.windows, before.windows);
    let listed: FilesystemList = host.json(&["block", "call", &id, "list"]);
    assert_eq!(listed.names, ["link", "note"]);
    assert!(!listed.truncated);
    let stat: FilesystemStat = host.json(&["block", "call", &id, "stat", "note"]);
    assert_eq!(
        stat,
        FilesystemStat {
            directory: false,
            file: true,
            size: 5
        }
    );
    for invalid in ["link", "../outside", "/etc/passwd", "./.."] {
        rejected(&host.socket, &["block", "stream", &id, "read", invalid]);
    }
    rejected(&host.socket, &["block", "call", &id, "metadata"]);
    rejected(&host.socket, &["session", "delete", "A"]);
    assert_eq!(status(&host), current);
    fs::rename(&path, host.path("moved")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("note"), b"replacement").unwrap();
    host.run(&["block", "assign", &id, "B"]);
    let after: BlockDescriptor = host.json(&["block", "inspect", &id]);
    assert_eq!(after.session, Some(b.id));
    host.run(&["session", "close", "B"]);
    assert!(block(&host.socket, &id).is_none());
    rejected(&host.socket, &["block", "stream", &id, "read", "note"]);
    host.run(&["undo"]);
    assert_eq!(host.run(&["block", "stream", &id, "read", "note"]), "hello");
    host.run(&["block", "assign", &id]);
    host.run(&["block", "close", &id]);
    assert_eq!(status(&host).services, 0);
}

#[test]
fn copy_from_a_block_preserves_its_root_and_discards_partial_files() {
    let host = Host::new();
    let root = host.path("src");
    fs::create_dir(&root).unwrap();
    let bytes = vec![7; 250_000];
    fs::write(root.join("note"), &bytes).unwrap();
    fs::write(root.join("empty"), []).unwrap();
    symlink("../other", root.join("link")).unwrap();
    fs::write(host.path("other"), b"outside").unwrap();
    let created: BlockDescriptor = host.json(&[
        "block",
        "new",
        "--kind",
        "filesystem",
        "--root",
        root.to_str().unwrap(),
    ]);
    let id = created.block.to_string();
    fs::rename(&root, host.path("renamed")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("note"), b"new").unwrap();

    let output = host.path("out");
    fs::create_dir(&output).unwrap();
    let path = output.to_str().unwrap();
    for invalid in ["../other", "link", "/other", "."] {
        rejected(&host.socket, &["cp", "--block", &id, invalid, path]);
        assert!(fs::read_dir(&output).unwrap().next().is_none());
    }
    host.run(&[
        "lua",
        "-e",
        r#"
        local ok, message = pcall(kade.cp, "note", kade.args[2], {
            block = kade.args[1],
            progress = function(i, n, total)
                assert(i == 1 and n > 0 and total == 250000)
                return false
            end,
        })
        assert(not ok and tostring(message):match("Copy canceled"), tostring(message))
    "#,
        &id,
        path,
    ]);
    assert!(fs::read_dir(&output).unwrap().next().is_none());
    let batch = ["cp", "--block", &id, "note", "empty", path];
    let note = output.join("note");
    let saved = host.run(&batch);
    let original = fs::metadata(&note).unwrap().ino();
    assert_eq!(fs::read(&note).unwrap(), bytes);
    assert_eq!(fs::metadata(output.join("empty")).unwrap().len(), 0);

    assert_eq!(host.run(&batch), saved);
    assert_eq!(fs::metadata(&note).unwrap().ino(), original);
    fs::write(host.path("renamed/note"), b"updated").unwrap();
    rejected(&host.socket, &["cp", "--block", &id, "note", path]);
    assert_eq!(fs::read(&note).unwrap(), bytes);
    assert_eq!(fs::metadata(&note).unwrap().ino(), original);

    host.run(&[
        "cp",
        "--replace",
        "--block",
        &id,
        "note",
        note.to_str().unwrap(),
    ]);
    assert_eq!(fs::read(&note).unwrap(), b"updated");
}

#[test]
fn a_failed_bind_and_a_duplicate_id_publish_no_revision() {
    let host = Host::new();
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port().try_into().unwrap();
    let before = status(&host);
    let key = request_id();
    let create = |port| {
        ApiRequest::Block(BlockRequest::Create {
            request_id: key,
            session: None,
            provider: ServiceSpec::ListenTunnel { port },
        })
    };
    host.reject(&create(Some(port)));
    assert_eq!(status(&host), before);
    let create = create(None);
    let launch = || {
        fixture::read_records::<BlockDescriptor>(fixture::send(&host.socket, &create))
            .unwrap()
            .remove(0)
    };
    let listening = launch();
    let BlockMetadata::Service(ServiceSpec::ListenTunnel { port: allocated }) = listening.metadata
    else {
        panic!("expected a listener");
    };
    assert_ne!(allocated, port);
    let endpoint: TunnelEndpoint =
        host.json(&["block", "call", &listening.block.to_string(), "endpoint"]);
    assert_eq!(endpoint.port, allocated);
    let active = status(&host);
    assert_eq!(launch(), listening);
    host.reject(&ApiRequest::Block(BlockRequest::Create {
        request_id: key,
        session: None,
        provider: ServiceSpec::DialTunnel { port },
    }));
    assert_eq!(status(&host), active);
    let mut pending = fixture::send(
        &host.socket,
        &ApiRequest::Block(BlockRequest::Stream {
            block: listening.block,
            request: BlockStream::Accept,
        }),
    );
    host.run(&["block", "close", &listening.block.to_string()]);
    let mut rest = Vec::new();
    pending.read_to_end(&mut rest).unwrap();
    host.reject(&create);
    assert_eq!(status(&host).services, 0);
    fixture::wait_for("listener released", || {
        TcpListener::bind((Ipv4Addr::LOCALHOST, allocated.get())).ok()
    });
}

#[test]
fn a_service_retry_finds_the_original_block_only_while_it_is_accessible() {
    let host = Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let next: SessionCreateReceipt = host.json(&["session", "new", "Next"]);
    let create = ApiRequest::Block(BlockRequest::Create {
        request_id: request_id(),
        session: Some(work.id),
        provider: ServiceSpec::ListenTunnel { port: None },
    });
    let replay = || {
        fixture::read_records::<BlockDescriptor>(fixture::send(&host.socket, &create))
            .unwrap()
            .remove(0)
    };
    let original = replay();
    let id = original.block.to_string();
    assert_eq!(original.session, Some(work.id));
    host.run(&["block", "assign", &id, "Next"]);
    let assigned = host.version();
    let moved = replay();
    assert_eq!(moved.block, original.block);
    assert_eq!(moved.metadata, original.metadata);
    assert_eq!(moved.session, Some(next.id));
    assert_eq!(host.version(), assigned);

    host.run(&["session", "close", "Next"]);
    host.reject(&create);
    host.run(&["undo"]);
    assert_eq!(replay(), moved);
    host.run(&["block", "close", &id]);
    let closed = host.version();
    host.reject(&create);
    assert_eq!(host.version(), closed);
    assert_eq!(status(&host).services, 0);
}

#[test]
fn a_tunnel_is_duplex_and_its_close_stops_active_streams() {
    let addresses: [IpAddr; 2] = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
    for address in addresses {
        let peer = TcpListener::bind((address, 0)).unwrap();
        check_duplex(&Host::new(), &peer);
    }
}

fn check_duplex(host: &Host, peer: &TcpListener) {
    let port = peer.local_addr().unwrap().port().to_string();
    let dial: BlockDescriptor =
        host.json(&["block", "new", "--kind", "dial-tunnel", "--port", &port]);
    let mut client = UnixStream::connect(&host.socket).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    open_tunnel(
        &mut client,
        &ApiRequest::Block(BlockRequest::Stream {
            block: dial.block,
            request: BlockStream::Connect,
        }),
    )
    .unwrap();
    let (mut remote, _) = peer.accept().unwrap();
    remote
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut buffer = [0; 5];
    client.write_all(b"hello").unwrap();
    remote.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"hello");
    remote.write_all(b"world").unwrap();
    client.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"world");
    host.run(&["block", "close", &dial.block.to_string()]);
    assert_eq!(remote.read(&mut buffer).unwrap(), 0);
    assert_eq!(client.read(&mut buffer).unwrap(), 0);
}

#[test]
fn accept_relays_a_half_close_and_a_response() {
    let host = Host::new();
    let listener: BlockDescriptor = host.json(&["block", "new", "--kind", "listen-tunnel"]);
    let BlockMetadata::Service(ServiceSpec::ListenTunnel { port }) = listener.metadata else {
        panic!("expected a listener");
    };
    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, port.get())).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut client = UnixStream::connect(&host.socket).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    open_tunnel(
        &mut client,
        &ApiRequest::Block(BlockRequest::Stream {
            block: listener.block,
            request: BlockStream::Accept,
        }),
    )
    .unwrap();
    tcp.write_all(b"hello").unwrap();
    tcp.shutdown(Shutdown::Write).unwrap();
    let mut message = String::new();
    client.read_to_string(&mut message).unwrap();
    assert_eq!(message, "hello");
    client.write_all(b"ok").unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    message.clear();
    tcp.read_to_string(&mut message).unwrap();
    assert_eq!(message, "ok");
}

#[test]
fn the_publisher_grant_and_the_service_owner_are_both_required() {
    use kade_protocol::api::block::BlockMethod;
    use kade_protocol::api::framing;
    use kade_protocol::api::framing::PUBLISHED_PEER;
    use serde_json::json;
    let host = Host::new();
    let port = 8123u16;
    let call = |peer: u8, permitted: bool, command: &ApiRequest| {
        let grant = json!({"id":vec![peer;32],"forward":if permitted {vec![port]}else{vec![]},"reverse":[]});
        let mut stream = host.open(PUBLISHED_PEER, &serde_json::to_vec(&grant).unwrap());
        framing::write_command(&mut stream, command).unwrap();
        frame::read_frame(&mut stream).unwrap()
    };
    let create = ApiRequest::Block(BlockRequest::Create {
        request_id: request_id(),
        session: None,
        provider: ServiceSpec::DialTunnel {
            port: port.try_into().unwrap(),
        },
    });
    let before = status(&host);
    let unassigned = ApiRequest::Block(BlockRequest::Create {
        request_id: request_id(),
        session: None,
        provider: ServiceSpec::ListenTunnel { port: None },
    });
    assert_eq!(call(1, true, &unassigned).0, b'e');
    assert_eq!(call(1, false, &create).0, b'e');
    assert_eq!(status(&host), before);
    let (tag, data) = call(1, true, &create);
    assert_eq!(tag, b't');
    let first: BlockDescriptor = serde_json::from_slice(&data).unwrap();
    let endpoint = ApiRequest::Block(BlockRequest::Method {
        block: first.block,
        request: BlockMethod::Endpoint,
    });
    assert_eq!(call(1, true, &endpoint).0, b'm');
    assert_eq!(call(1, false, &endpoint).0, b'e');
    assert_eq!(call(2, true, &endpoint).0, b'e');
    let close = ApiRequest::Block(BlockRequest::Close { block: first.block });
    assert_eq!(call(2, true, &close).0, b'e');
    let (tag, data) = call(2, true, &create);
    assert_eq!(tag, b't');
    let second: BlockDescriptor = serde_json::from_slice(&data).unwrap();
    assert_ne!(first.block, second.block);
    assert_eq!(call(1, true, &close).0, b'x');
    assert_eq!(call(1, true, &create).0, b'e');
    assert_eq!(status(&host).services, 1);
}
