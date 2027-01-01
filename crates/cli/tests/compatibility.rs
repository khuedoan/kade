//! Exercise protocol checks over real local sockets.

#![cfg(test)]

#[path = "compatibility/commands.rs"]
mod commands;
mod support;

use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, COMMAND, PROBE, WORKSPACE_CATALOG};
use kade_protocol::terminal::Address;
use kade_protocol::{ErrorCode, Rejection, frame};
use rustix::net;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use support::{HOST, Process};

const SECRET: &str = "kade-private-value-5988";

fn catalog(protocol: u16, epoch: &str, revision: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "protocol": protocol, "epoch": epoch, "revision": revision, "terminals": [], "sessions": [], "windows": [],
        "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
    }))
    .unwrap()
}

fn serve(binary: &Path, socket: &Path) -> Process {
    let dir = socket.parent().unwrap();
    support::ready_host(
        Command::new(binary)
            .current_dir(dir)
            .env("SHELL", "/bin/sh")
            .env("ENV", "/dev/null")
            .env_remove("KADE_RESUME")
            .env("XDG_CONFIG_HOME", dir)
            .env("XDG_STATE_HOME", dir)
            .env("KADE_HOST_NAME", SECRET)
            .env("RUST_LOG", "trace")
            .stderr(fs::File::create(dir.join("server.log")).unwrap()),
        socket,
    )
}

fn client(binary: &Path, socket: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(binary);
    command
        .env("KADE_SOCKET", socket)
        .env("OSC7577_TOKEN", SECRET)
        .env_remove("KADE_TERMINAL")
        .env_remove("KADE_BLOCK")
        .args(args);
    command
}

fn run(binary: &Path, socket: &Path, args: &[&str]) -> Vec<u8> {
    let output = client(binary, socket, args).output().expect("run CLI");
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    output.stdout
}

fn api(socket: &Path, args: &[&str]) -> Value {
    serde_json::from_slice(&run(Path::new(HOST), socket, args)).expect("CLI JSON")
}

fn observe_client(args: &[&str], exchange: impl FnOnce(&UnixListener)) -> Output {
    let dir = support::private_runtime();
    let socket = dir.path().join("host.sock");
    let listener = support::listen(&socket);

    let mut child = client(Path::new(HOST), &socket, args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    exchange(&listener);
    support::wait_for("CLI shutdown", || child.try_wait().unwrap());
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);

    child.wait_with_output().unwrap()
}

fn scripted_host(args: &[&str], reply: &(u8, Vec<u8>), expected_command: Option<&str>) -> Output {
    observe_client(args, |listener| {
        let mut stream = support::accept_probe(listener);
        frame::write_frame(&mut stream, reply.0, &reply.1).unwrap();
        if let Some(operation) = expected_command {
            let (kind, bytes) = frame::read_frame(&mut stream).unwrap();
            assert_eq!(kind, COMMAND);
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap()["op"],
                operation
            );
            frame::write_frame(&mut stream, b'x', &[]).unwrap();
        }

        support::expect_eof(&mut stream);
    })
}

#[test]
fn incompatible_catalog_stops_cli_before_publishing_a_record() {
    let catalog = catalog(WORKSPACE_PROTOCOL + 1, SECRET, 1);

    for (args, scope) in [
        (&["api", "catalog"][..], WORKSPACE_CATALOG),
        (&["api", "watch"][..], WORKSPACE_CATALOG),
        (
            &["focus", "next", "-s", "11111111111111111111111111111111"][..],
            WORKSPACE_CATALOG,
        ),
        (
            &[
                "block", "move", "main", "1", "1", "left", "--anchor", "logs",
            ][..],
            WORKSPACE_CATALOG,
        ),
    ] {
        let output = observe_client(args, |listener| {
            let mut stream = support::accept(listener);
            assert_eq!(
                frame::read_frame(&mut stream).unwrap(),
                (CATALOG_SUBSCRIBE, scope.to_vec())
            );
            frame::write_frame(&mut stream, b'm', &catalog).unwrap();
            support::expect_eof(&mut stream);
        });

        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("Incompatible workspace protocol"),
            "{args:?}: {error}"
        );
        assert!(!error.contains(SECRET), "{args:?}");
    }
}

#[test]
fn catalog_exits_after_one_update_and_watch_follows() {
    for (protocol, args, snapshots) in [
        (WORKSPACE_PROTOCOL, ["api", "catalog"], 1_u8),
        (WORKSPACE_PROTOCOL, ["api", "watch"], 2),
        (26, ["api", "watch"], 2),
        (23, ["api", "watch"], 2),
    ] {
        let output = observe_client(&args, |listener| {
            let mut stream = support::accept(listener);
            assert_eq!(
                frame::read_frame(&mut stream).unwrap(),
                (CATALOG_SUBSCRIBE, WORKSPACE_CATALOG.to_vec())
            );

            frame::write_frame(
                &mut stream,
                b'm',
                &catalog(protocol, "00000000000000000000000000000001", 1),
            )
            .unwrap();
            if snapshots > 1 {
                let delta = json!({"base":{"epoch":"00000000000000000000000000000001","revision":1}, "revision":2,"focus":null});
                frame::write_frame(&mut stream, b'd', &serde_json::to_vec(&delta).unwrap())
                    .unwrap();
                ErrorCode::Rejected
                    .write(&mut stream, "end of test")
                    .unwrap();
            }

            support::expect_eof(&mut stream);
        });

        let values = serde_json::Deserializer::from_slice(&output.stdout)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(values.len(), usize::from(snapshots), "{args:?}");
        assert!(
            values
                .iter()
                .all(|snapshot| snapshot["protocol"] == protocol)
        );
        assert_eq!(output.status.success(), snapshots == 1, "{args:?}");
    }
}

fn advertised(protocol: u16) -> (u8, Vec<u8>) {
    let info = json!({
        "protocol": protocol, "epoch": "00000000000000000000000000000001", "host_name": SECRET, "host_build": {"version":"1.2.3","source":SECRET},
        "credentials": SECRET,
    });
    (PROBE, serde_json::to_vec(&info).unwrap())
}

#[test]
fn compatibility_matches_lean() {
    let traces = include_str!("fixtures/compatibility.tsv");
    assert_eq!(traces.lines().count(), 27);

    for line in traces.lines() {
        let [discovery, operation, writes]: [&str; 3] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let reply = match discovery {
            "failed" => (b'e', ErrorCode::Rejected.encode("Access denied")),
            version => advertised(version.parse().unwrap()),
        };

        let command = match operation {
            "block.rename" => &json!({"op":"block.rename","terminal":Address::decode(&[1;48]).unwrap(),"label":"test"}).to_string(),
            "server.info" => r#"{"op":"server.info"}"#,
            "client.resolve_undo" => r#"{"op":"client.resolve_undo","selector":"latest"}"#,
            _ => panic!("unknown model operation"),
        };

        let permitted = writes == "1";
        let args = ["api", "request", command];
        let output = match (discovery, permitted) {
            ("23" | "26" | "27", true) => observe_client(&args, |listener| {
                let mut first = support::accept_probe(listener);
                frame::write_frame(&mut first, reply.0, &reply.1).unwrap();
                support::expect_eof(&mut first);

                let mut confirmed = accept_old_probe(listener, discovery.parse().unwrap());
                frame::write_frame(&mut confirmed, reply.0, &reply.1).unwrap();
                let (kind, actual) = frame::read_frame(&mut confirmed).unwrap();
                assert_eq!(kind, COMMAND);
                assert_eq!(
                    serde_json::from_slice::<Value>(&actual).unwrap(),
                    serde_json::from_str::<Value>(command).unwrap(),
                );
                frame::write_frame(&mut confirmed, b'x', &[]).unwrap();
                support::expect_eof(&mut confirmed);
            }),
            _ => scripted_host(&args, &reply, permitted.then_some(operation)),
        };
        assert_eq!(output.status.success(), permitted, "{line}");
    }
}

fn accept_old_probe(listener: &UnixListener, protocol: u16) -> UnixStream {
    let mut stream = support::accept(listener);
    assert_eq!(
        frame::read_frame(&mut stream).unwrap(),
        (PROBE, protocol.to_be_bytes().to_vec())
    );
    stream
}

#[test]
fn legacy_commands_require_the_same_protocol_and_run_on_the_command_stream() {
    let (_, legacy) = advertised(26);
    let (_, current) = advertised(WORKSPACE_PROTOCOL);
    let mut restarted: Value = serde_json::from_slice(&legacy).unwrap();
    restarted["epoch"] = json!("02".repeat(16));
    for confirmed in [current, serde_json::to_vec(&restarted).unwrap()] {
        let output = observe_client(&["list"], |listener| {
            let mut first = support::accept_probe(listener);
            frame::write_frame(&mut first, PROBE, &legacy).unwrap();
            support::expect_eof(&mut first);

            let mut second = accept_old_probe(listener, 26);
            frame::write_frame(&mut second, PROBE, &confirmed).unwrap();
            support::expect_eof(&mut second);
        });
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"");
        assert!(String::from_utf8_lossy(&output.stderr).contains("host restarted"));
    }
}

#[test]
fn block_swap_requires_protocol_27_before_writing_the_command() {
    let first = "01".repeat(16);
    let second = "02".repeat(16);
    let epoch = "00000000000000000000000000000001";
    let pane =
        |id: &str| json!({"window": id, "process": {"boot": epoch, "block": id, "process": id}});
    let command = json!({
        "op": "block.swap",
        "request_id": first,
        "at": {"epoch": epoch, "revision": 5},
        "first": pane(&first),
        "second": pane(&second),
    })
    .to_string();
    let args = ["api", "request", &command];
    for protocol in [23, 26] {
        let output = scripted_host(&args, &advertised(protocol), None);
        assert!(!output.status.success());
        assert_eq!(output.stdout, [] as [u8; 0]);
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("block.swap requires workspace protocol 27")
        );
    }
    assert!(
        scripted_host(&args, &advertised(WORKSPACE_PROTOCOL), Some("block.swap"))
            .status
            .success()
    );
}

#[test]
fn status_reports_the_legacy_protocol_and_check_succeeds() {
    for protocol in [23, 26] {
        let (_, info) = advertised(protocol);
        let output = observe_client(&["server", "check"], |listener| {
            let mut first = support::accept_probe(listener);
            frame::write_frame(&mut first, PROBE, &info).unwrap();
            support::expect_eof(&mut first);

            let mut second = accept_old_probe(listener, protocol);
            frame::write_frame(&mut second, PROBE, &info).unwrap();
            support::expect_eof(&mut second);
        });
        assert!(output.status.success());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["state"], "compatible");
        assert_eq!(report["protocol"], protocol);
        assert_eq!(report["client_protocol"], WORKSPACE_PROTOCOL);
    }
}

#[test]
fn window_layout_build_requires_the_current_protocol() {
    let layout = scripted_host(
        &["window", "new", "--layout", r#"{"pane":{}}"#],
        &advertised(26),
        None,
    );
    assert!(!layout.status.success(), "{layout:?}");
    assert_eq!(layout.stdout, b"");
    assert!(String::from_utf8_lossy(&layout.stderr).contains("window.build"));

    let (_, info) = advertised(26);
    observe_client(&["window", "new"], |listener| {
        let mut first = support::accept_probe(listener);
        frame::write_frame(&mut first, PROBE, &info).unwrap();
        support::expect_eof(&mut first);

        let mut second = accept_old_probe(listener, 26);
        frame::write_frame(&mut second, PROBE, &info).unwrap();
        let (kind, request) = frame::read_frame(&mut second).unwrap();
        assert_eq!(kind, COMMAND);
        assert_eq!(
            serde_json::from_slice::<Value>(&request).unwrap()["op"],
            "window.launch"
        );
        frame::write_frame(&mut second, b'x', &[]).unwrap();
        support::expect_eof(&mut second);
    });
}

#[test]
fn cli_undo_retries_the_exact_mutation_after_a_lost_reply() {
    let id = "11111111111111111111111111111111";
    let epoch = "00000000000000000000000000000001";
    for window in [None, Some(id)] {
        let args = if window.is_some() {
            &["window", "undo", id][..]
        } else {
            &["undo"][..]
        };
        let mut target = json!({"version":{"epoch":epoch,"revision":5}});
        if let Some(window) = window {
            target["window"] = json!(window);
        }
        let output = observe_client(args, |listener| {
            let receive = || {
                let mut stream = support::accept_probe(listener);
                let (tag, info) = advertised(WORKSPACE_PROTOCOL);
                frame::write_frame(&mut stream, tag, &info).unwrap();
                let (tag, bytes) = frame::read_frame(&mut stream).unwrap();
                assert_eq!(tag, COMMAND);
                (stream, bytes)
            };
            let (mut lookup, bytes) = receive();
            let selector = window.map_or_else(|| json!("latest"), |id| json!({"window":id}));
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"op":"client.resolve_undo","selector":selector}),
            );
            frame::write_frame(&mut lookup, b'm', &serde_json::to_vec(&target).unwrap()).unwrap();
            frame::write_frame(&mut lookup, b'x', &[]).unwrap();
            drop(lookup);

            let (first, original) = receive();
            assert_eq!(
                serde_json::from_slice::<Value>(&original).unwrap(),
                json!({"op":"client.undo_close","target":{"resolved":target}}),
            );
            drop(first);

            let (mut retry, bytes) = receive();
            assert_eq!(bytes, original);
            if window.is_none() {
                let receipt = json!({"version":{"epoch":epoch,"revision":6},"windows":[]});
                frame::write_frame(&mut retry, b't', &serde_json::to_vec(&receipt).unwrap())
                    .unwrap();
                frame::write_frame(&mut retry, b'x', &[]).unwrap();
            } else {
                ErrorCode::Rejected
                    .write(&mut retry, "Close expired")
                    .unwrap();
            }
        });
        if window.is_none() {
            assert!(output.status.success(), "{output:?}");
            let receipt = serde_json::from_slice::<Value>(&output.stdout).unwrap();
            assert_eq!(receipt["version"]["revision"], 6);
        } else {
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("Close expired"));
            assert_eq!(output.stdout, [] as [u8; 0]);
        }
    }
}

#[test]
fn an_incompatible_host_stops_every_command_before_mutation() {
    for args in [
        &["wait", "main"][..],
        &["capture", "main", "--to-cursor"],
        &["block", "rename", "main", SECRET],
        &[
            "lua",
            "-e",
            "local id=string.rep('1',32); kade.request({op='block.rename',terminal={boot=id,block=id,process=id},label='test'})",
        ],
        &["send", "main", SECRET],
        &["run", "--", "true"],
        &["window", "new", "--wait", "--", "true"],
        &[
            "session",
            "new",
            "Build",
            "--window",
            r#"{"layout":{"split":{"axis":"x","ratio":0.5,"first":{"pane":{}},"second":{"pane":{}}}}}"#,
        ],
    ] {
        let output = scripted_host(args, &advertised(WORKSPACE_PROTOCOL + 1), None);
        assert!(!output.status.success(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("Incompatible workspace protocol"), "{error}");
    }
}

fn launch_request(args: &[&str]) -> Value {
    let mut request = Value::Null;
    let output = observe_client(args, |listener| {
        let read_request = || {
            let mut stream = support::accept_probe(listener);
            let (kind, info) = advertised(WORKSPACE_PROTOCOL);
            frame::write_frame(&mut stream, kind, &info).unwrap();
            let (kind, bytes) = frame::read_frame(&mut stream).unwrap();
            assert_eq!(kind, COMMAND);
            (stream, serde_json::from_slice::<Value>(&bytes).unwrap())
        };
        if args.contains(&"--session") || args.contains(&"anchor") {
            let mut stream = support::accept(listener);
            assert_eq!(
                frame::read_frame(&mut stream).unwrap(),
                (CATALOG_SUBSCRIBE, WORKSPACE_CATALOG.to_vec())
            );
            let mut view: Value =
                serde_json::from_slice(&catalog(WORKSPACE_PROTOCOL, &"01".repeat(16), 1)).unwrap();
            view["sessions"] = json!([{"id":"a".repeat(32),"name":"Project"}]);
            view["windows"] = json!([{
                "id": "0123456789abcdef0123456789abcdef", "session": "a".repeat(32),
                "is_active": true, "focused_block_id": "01".repeat(16),
                "layout": {"name": "Editor", "blocks": ["01".repeat(16)], "tree": {"k":"p","i":0}}
            }]);
            view["terminals"] = json!([{
                "name": "anchor", "session": "a".repeat(32),
                "block_id": "01".repeat(16), "process_id": "01".repeat(16)
            }]);
            frame::write_frame(&mut stream, b'm', &serde_json::to_vec(&view).unwrap()).unwrap();
            support::expect_eof(&mut stream);
        }
        let (mut stream, launch) = read_request();
        request = launch;
        ErrorCode::Rejected
            .write(&mut stream, "stop before launch")
            .unwrap();
        support::expect_eof(&mut stream);
    });

    assert!(!output.status.success(), "{args:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("stop before launch"));

    request
}

#[test]
fn launch_syntax_keeps_command_arguments_and_resolves_explicit_targets() {
    let command = json!(["tool", "--block", "literal"]);
    let job = launch_request(&["run", "tool", "--block", "literal"]);
    assert_eq!(job["op"], "terminal.run");
    assert_eq!(job["argv"], command);

    let tab = launch_request(&["window", "new", "--", "tool", "--block", "literal"]);
    assert_eq!(tab["target"]["kind"], "new_window");
    assert_eq!(tab["argv"], command);

    let unassigned = launch_request(&["run", "--no-session", "tool"]);
    assert_eq!(unassigned["target"]["kind"], "new_window");

    let named = launch_request(&["window", "new", "--session", "project"]);
    assert_eq!(named["target"]["kind"], "new_window");
    assert_eq!(named["target"]["session"], "a".repeat(32));
    let id = "a".repeat(32);
    let direct = launch_request(&["window", "new", "--session", &id]);
    assert_eq!(direct["target"]["session"], id);

    let window_id = "0123456789abcdef0123456789abcdef";
    let half = launch_request(&["window", "split", window_id, "anchor"]);
    assert_eq!(half["target"]["direction"], "right");
    assert!(half["target"].get("percent").is_none());

    let explicit = launch_request(&["window", "split", window_id, "anchor", "--percent=50"]);
    assert_eq!(explicit["target"]["percent"], 50);

    let split = launch_request(&[
        "window",
        "split",
        window_id,
        "anchor",
        "best-fit",
        "--percent=40",
    ]);
    let target = &split["target"];
    assert_eq!(target["kind"], "split");
    assert_eq!(target["id"], window_id);
    assert_eq!(target["anchor"], json!(Address::decode(&[1; 48]).unwrap()));
    assert_eq!(target["direction"], "best_fit");
    assert_eq!(target["percent"], 40);
}

#[test]
fn diagnostics_report_a_missing_or_invalid_runtime_directory() {
    let state = support::private_runtime();
    for action in ["status", "check", "diagnose"] {
        for runtime in [None, Some(SECRET)] {
            let mut command = Command::new(HOST);
            command
                .env_remove("KADE_SOCKET")
                .env("XDG_STATE_HOME", state.path())
                .env_remove("XDG_RUNTIME_DIR");
            if let Some(runtime) = runtime {
                command.env("XDG_RUNTIME_DIR", runtime);
            }

            let output = command.args(["server", action]).output().unwrap();
            assert_eq!(output.status.success(), action != "check");

            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["state"], "offline");
            assert!(
                report["advice"]
                    .as_str()
                    .unwrap()
                    .contains("XDG_RUNTIME_DIR")
            );
            assert!(!report.to_string().contains(SECRET));
        }
    }
}

#[test]
fn a_full_socket_queue_times_out_before_the_probe() {
    let dir = support::private_runtime();
    let socket = dir.path().join(SECRET);
    let listener = support::listen(&socket);
    net::listen(&listener, 0).unwrap();
    let queued = UnixStream::connect(&socket).unwrap();

    let mut child = Process(
        client(Path::new(HOST), &socket, &["server", "check"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let status = child.wait("server diagnostics");
    assert!(!status.success());
    let report: Value = serde_json::from_reader(child.0.stdout.take().unwrap()).unwrap();
    assert_eq!(report["state"], "unresponsive");
    assert!(!report.to_string().contains(SECRET));

    drop(queued);
}

#[test]
fn check_times_out_when_a_host_accepts_without_answering() {
    let dir = support::private_runtime();
    let socket = dir.path().join("silent.sock");
    let listener = support::listen(&socket);
    let mut child = client(Path::new(HOST), &socket, &["server", "check"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stream = support::accept(&listener);
    assert_eq!(frame::read_frame(&mut stream).unwrap().0, PROBE);
    support::expect_eof(&mut stream);

    support::wait_for("CLI shutdown", || child.try_wait().unwrap());
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());

    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["state"], "unresponsive");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn diagnostics_distinguish_offline_invalid_and_incompatible_hosts() {
    let dir = support::private_runtime();
    let missing = dir.path().join(SECRET);
    let result = client(Path::new(HOST), &missing, &["server", "check"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["state"],
        "offline"
    );

    let report = api(&missing, &["server", "diagnose"]);
    assert_eq!(report["state"], "offline");
    assert!(!report.to_string().contains(SECRET));

    for (reply, state) in [
        (advertised(WORKSPACE_PROTOCOL + 1), "incompatible"),
        ((PROBE, b"{}".to_vec()), "invalid_response"),
        (
            (b'e', ErrorCode::Rejected.encode(SECRET)),
            "invalid_response",
        ),
    ] {
        let check = scripted_host(&["server", "check"], &reply, None);
        assert!(!check.status.success());

        let output = scripted_host(&["server", "diagnose"], &reply, None);
        assert!(output.status.success());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["state"], state);
        assert!(!report.to_string().contains(SECRET));
        assert_eq!(report["client_protocol"], WORKSPACE_PROTOCOL);

        if state == "incompatible" {
            assert_eq!(report["protocol"], WORKSPACE_PROTOCOL + 1);
        }
    }
}

fn check_capture_diagnostics(host: &Path, socket: &Path) {
    let snapshot: WorkspaceSnapshot =
        serde_json::from_value(api(socket, &["api", "catalog"])).unwrap();
    let terminal = snapshot.catalog.process("main").unwrap();
    let request = json!({"op":"terminal.capture","terminal":terminal}).to_string();
    let mut capture = client(host, socket, &["api", "request", &request]);
    let output = capture.env("RUST_LOG", "trace").output().unwrap();
    assert!(output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let bytes: Vec<u8> = serde_json::from_value(reply["output"].clone()).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains(SECRET));
    let trace = String::from_utf8(output.stderr).unwrap();
    assert!(trace.contains("capture"), "{trace}");
    assert!(!trace.contains(SECRET), "{trace}");
    let quiet = capture.env("RUST_LOG", "off").output().unwrap();
    assert!(quiet.status.success());
    assert_eq!(quiet.stderr, b"");
}

#[test]
fn host_reports_only_request_metadata_and_rejects_unknown_commands() {
    let dir = support::private_runtime();
    let socket = dir.path().join("host.sock");
    let host = Path::new(HOST);
    let _server = serve(host, &socket);

    let status = api(&socket, &["server", "status"]);
    assert_eq!(status["state"], "connected");
    assert_eq!(status["host_name"], SECRET);
    assert_eq!(status["host_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(api(&socket, &["server", "check"])["state"], "connected");

    let info = api(&socket, &["api", "request", r#"{"op":"server.info"}"#]);
    let methods = api(&socket, &["api", "methods"]);
    let before = api(&socket, &["api", "catalog"]);

    assert_eq!(status["epoch"], before["epoch"]);
    assert_eq!(before["protocol"], info["records"][0]["protocol"]);
    assert_eq!(methods["protocol"], before["protocol"]);

    for op in [
        "block.event",
        "server.info",
        "server.logs",
        "block.rename",
        "server.wait",
        "terminal.capture",
        "terminal.resolve",
    ] {
        assert!(
            methods["operations"]
                .as_array()
                .unwrap()
                .contains(&json!(op))
        );
    }

    let mut stream = UnixStream::connect(&socket).unwrap();
    frame::write_frame(
        &mut stream,
        COMMAND,
        br#"{"op":"future","pane":"main","label":"new"}"#,
    )
    .unwrap();

    let (kind, error) = frame::read_frame(&mut stream).unwrap();
    assert_eq!(kind, b'e');
    assert_eq!(
        Rejection::decode(&error).unwrap().code,
        ErrorCode::UnknownOperation
    );

    let mut stream = UnixStream::connect(&socket).unwrap();
    frame::write_frame(&mut stream, PROBE, &(WORKSPACE_PROTOCOL + 1).to_be_bytes()).unwrap();
    let (kind, _) = frame::read_frame(&mut stream).unwrap();
    assert_eq!(kind, PROBE);
    support::expect_eof(&mut stream);
    assert_eq!(before, api(&socket, &["api", "catalog"]));

    run(
        host,
        &socket,
        &["send", "--submit", "main", &format!("echo {SECRET}")],
    );
    support::wait_for("a command to reach the pane", || {
        let capture = run(host, &socket, &["capture", "main"]);
        String::from_utf8_lossy(&capture)
            .lines()
            .any(|line| line == SECRET)
            .then_some(())
    });

    check_capture_diagnostics(host, &socket);

    let failed = client(host, &socket, &["capture", SECRET])
        .output()
        .unwrap();
    assert!(!failed.status.success());

    let logs = api(&socket, &["server", "logs"]);
    assert!(!logs.to_string().contains(SECRET));
    let logs = logs.as_array().unwrap();
    assert!(
        logs.iter()
            .any(|r| r["operation"] == "block.event" && r["success"] == true)
    );
    assert!(
        logs.iter()
            .any(|r| r["operation"] == "terminal.resolve" && r["success"] == false)
    );

    let report = api(&socket, &["server", "diagnose"]);
    assert_eq!(report["state"], "connected");
    assert!(
        report["logs"]
            .as_array()
            .is_some_and(|logs| !logs.is_empty())
    );
    assert!(!report.to_string().contains(SECRET));
    let trace = fs::read_to_string(dir.path().join("server.log")).unwrap();
    assert!(
        trace.contains("block.event") && trace.contains("terminal.capture"),
        "{trace}"
    );
    assert!(trace.contains(info["records"][0]["epoch"].as_str().unwrap()));
    assert!(!trace.contains(SECRET), "{trace}");
}

#[test]
fn rename_receipts_follow_only_actual_changes() {
    let dir = support::private_runtime();
    let path = dir.path().join("host.sock");
    let socket = path.as_path();
    let _server = serve(Path::new(HOST), socket);
    let before = api(socket, &["api", "catalog"]);
    let mut revision = before["revision"].as_u64().unwrap();
    let snapshot: WorkspaceSnapshot = serde_json::from_value(before.clone()).unwrap();
    let process = snapshot.catalog.process("main").unwrap();

    for (label, changed) in [(Some("Build"), true), (Some("Build"), false), (None, true)] {
        let command = json!({"op": "block.rename", "terminal": process, "label": label});
        let mut stream = UnixStream::connect(socket).unwrap();
        frame::write_frame(&mut stream, COMMAND, &serde_json::to_vec(&command).unwrap()).unwrap();

        revision += u64::from(changed);
        {
            let (op, bytes) = frame::read_frame(&mut stream).unwrap();
            assert_eq!(op, b't');
            let receipt: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(receipt["epoch"], before["epoch"]);
            assert_eq!(receipt["revision"], revision);
        }
        assert_eq!(frame::read_frame(&mut stream).unwrap(), (b'x', vec![]));

        let current = api(socket, &["api", "catalog"]);
        assert_eq!(current["terminals"][0]["label"], json!(label));
        assert_eq!(current["revision"], revision);
    }
}

#[test]
fn send_binds_the_target_before_reading_standard_input() {
    use std::io::Write as _;

    let dir = support::private_runtime();
    let path = dir.path().join("send.sock");
    let listener = support::listen(&path);
    let mut child = Process(
        client(Path::new(HOST), &path, &["send", "label"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let process = support::resolve_terminal(&listener, "label");
    child.0.stdin.take().unwrap().write_all(b"input").unwrap();

    let mut stream = support::accept_probe(&listener);
    let (kind, info) = advertised(WORKSPACE_PROTOCOL);
    frame::write_frame(&mut stream, kind, &info).unwrap();
    let (kind, bytes) = frame::read_frame(&mut stream).unwrap();
    assert_eq!(kind, COMMAND);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({
            "op":"block.event", "process":process, "event":{"text":"input"},
        })
    );
    ErrorCode::Replaced
        .write(&mut stream, "stale process")
        .unwrap();
    support::expect_eof(&mut stream);
    assert!(!child.wait("stale terminal rejection").success());
}

#[test]
fn file_edits_stop_before_writing_to_an_older_host() {
    let command = json!({
        "op": "window.files",
        "id": "01".repeat(16),
        "at": {"epoch": "02".repeat(16), "revision": 1},
    })
    .to_string();
    for protocol in [23, 26, 27] {
        let output = scripted_host(&["api", "request", &command], &advertised(protocol), None);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("window.files requires workspace protocol 28")
        );
    }
}
