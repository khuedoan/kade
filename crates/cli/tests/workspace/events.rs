use crate::fixture::{Host, Process};
use crate::{clients, support};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{COMMAND, PROBE};
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::Address;
use kade_protocol::{RegistrationId, frame};
use serde_json::{Value, json};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

pub(super) struct Watch {
    process: Process,
    lines: Receiver<String>,
}

impl Watch {
    pub(super) fn start(command: &mut Command, args: &[&str]) -> Self {
        let mut process = Process(
            command
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = process.0.stdout.take().unwrap();
        let (send, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self { process, lines }
    }

    pub(super) fn first(&self, mut publish: impl FnMut()) -> String {
        support::wait_for("first flushed event", || {
            publish();
            self.lines.recv_timeout(Duration::from_millis(250)).ok()
        })
    }

    fn until(&self, kind: &str) -> Value {
        support::wait_for(kind, || {
            let message = self.next();
            (message["kind"] == kind).then_some(message)
        })
    }

    pub(super) fn next(&self) -> Value {
        let line = self.lines.recv_timeout(WAIT).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    pub(super) fn interrupt(mut self) {
        assert!(
            Command::new("kill")
                .args(["-INT", &self.process.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        assert!(self.process.wait("interrupt").success());
    }

    fn disconnected(mut self) {
        assert!(self.process.wait("host disconnect").success());
        let mut message = String::new();
        self.process
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut message)
            .unwrap();
        assert_eq!(message, "Workspace event host disconnected\n");
    }
}

#[test]
fn events_show_session_lifecycle_and_all_includes_clients() {
    let host = Host::new();
    let work: Value = host.json(&["session", "new", "Build"]);
    let session = work["id"].as_str().unwrap();
    let default = Watch::start(&mut host.command(), &["events"]);
    let mut next = 0;
    let first = default.first(|| {
        next += 1;
        host.run(&["session", "rename", session, &format!("Build {next}")]);
    });
    assert!(first.starts_with("session_renamed "));
    assert!(first.contains(&format!("session={session}")));
    assert!(first.contains("name=\"Build "));

    let all = Watch::start(
        &mut host.command(),
        &[
            "--server",
            &format!("unix://{}", host.socket.display()),
            "events",
            "--all",
            "--json",
        ],
    );
    all.first(|| {
        next += 1;
        host.run(&["session", "rename", session, &format!("Build {next}")]);
    });
    let observe_registration = || {
        let client = clients::register(&host.socket, "event-test");
        let connected = all.until("client_connected");
        assert_eq!(connected["client"], "event-test");
        let id: RegistrationId =
            serde_json::from_value(connected["registration"].clone()).expect("registration ID");
        drop(client);
        let disconnected = all.until("client_disconnected");
        assert_eq!(disconnected["client"], "event-test");
        assert_eq!(disconnected["registration"], json!(id));
        id
    };
    assert_ne!(observe_registration(), observe_registration());

    let unrelated: Value = host.json(&["session", "new", "Unrelated"]);
    let line = support::wait_for("created session", || {
        let line = default.lines.recv_timeout(WAIT).unwrap();
        if line.starts_with("session_renamed ") {
            return None;
        }
        Some(line)
    });
    assert_eq!(
        line,
        format!(
            "session_created session={} name=\"Unrelated\"",
            unrelated["id"].as_str().unwrap()
        )
    );
    assert_eq!(
        default.lines.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );

    host.stop();
    default.disconnected();
    all.disconnected();
}

#[test]
fn events_follow_a_session_across_transfer_close_rename_and_undo() {
    let host = Host::new();
    let source: Value = host.json(&["session", "new", "Build"]);
    let target: Value = host.json(&["session", "new", "Review"]);
    let source_id = source["id"].as_str().unwrap();
    let target_id = target["id"].as_str().unwrap();
    let source_watch = Watch::start(&mut host.command(), &["events", "-s", "Build", "--json"]);
    let target_watch = Watch::start(&mut host.command(), &["events", "-s", target_id, "--json"]);

    source_watch.first(|| {
        host.run(&["window", "new", "--session", "Build", "--focus=false"]);
    });
    let mut rename = 0;
    target_watch.first(|| {
        rename += 1;
        host.run(&["session", "rename", target_id, &format!("Review {rename}")]);
    });

    let window: WindowView = host.json(&["window", "new", "--session", "Build", "--focus=false"]);
    let window_id = window.id.to_string();
    let pane = host.name(window.layout.blocks[0]);
    let process = serde_json::to_value(host.process(&pane)).unwrap();
    host.run(&["window", "session", target_id, &window_id]);
    for watch in [&source_watch, &target_watch] {
        let event = watch.until("pane_transferred");
        assert_eq!(event["session"], target_id);
        assert_eq!(event["previous_session"], source_id);
        assert_eq!(event["process"], process);
    }

    host.run(&["session", "close", target_id]);
    let closed = target_watch.until("pane_closed");
    assert_eq!(closed["session"], target_id);
    assert_eq!(closed["process"], process);
    assert_eq!(target_watch.until("session_closed")["session"], target_id);
    host.run(&["session", "undo", target_id]);
    let restored = target_watch.until("pane_restored");
    assert_eq!(restored["session"], target_id);
    assert_eq!(restored["process"], process);
    assert_eq!(target_watch.until("session_restored")["session"], target_id);
    host.run(&["session", "rename", source_id, "Compile"]);
    assert_eq!(source_watch.until("session_renamed")["name"], "Compile");

    source_watch.interrupt();
    target_watch.interrupt();
}

#[test]
fn events_reject_unknown_and_ambiguous_sessions() {
    let host = Host::new();
    for args in [
        ["events", "--session", "missing"],
        ["events", "--session", "00000000000000000000000000000001"],
    ] {
        let output = host.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("Error: session target {:?} not found\n", args[2])
        );
    }
    host.run(&["session", "new", "Same"]);
    host.run(&["session", "new", "Same"]);
    let output = host
        .command()
        .args(["events", "-s", "Same"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("session target \"Same\" is ambiguous")
    );

    let output = host
        .command()
        .args(["events", "-s", "Same", "--all"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be used with"));
}

#[test]
fn events_limit_startup_and_reject_a_truncated_frame() {
    let dir = super::fixture::private_runtime();
    let socket = dir.path().join("tty.sock");
    let listener = support::listen(&socket);
    let start = |args: &[&str]| {
        Process(
            super::fixture::cli(&socket)
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };

    let request = |method| {
        let mut peer = support::accept_probe(&listener);
        let process = Address::decode(&[1; 48]).unwrap();
        let info = json!({
            "protocol": WORKSPACE_PROTOCOL, "epoch": process.boot, "host_build": {"version":"test"},
        });
        frame::write_frame(&mut peer, PROBE, &serde_json::to_vec(&info).unwrap()).unwrap();
        let (op, request) = frame::read_frame(&mut peer).unwrap();
        assert_eq!(op, COMMAND);
        assert_eq!(
            serde_json::from_slice::<Value>(&request).unwrap()["op"],
            method
        );
        peer
    };

    let mut cli = start(&["events", "--timeout", "1s"]);
    let mut peer = request("server.events");
    assert!(!cli.wait("subscription startup timeout").success());
    support::expect_eof(&mut peer);

    let mut cli = start(&["events", "--timeout", "1s"]);
    let mut peer = request("server.events");
    frame::write_frame(&mut peer, b'r', &[]).unwrap();
    frame::write_frame(&mut peer, b'h', &[]).unwrap();
    thread::sleep(Duration::from_millis(1100));
    assert!(
        cli.0.try_wait().unwrap().is_none(),
        "startup timeout ended the live stream"
    );
    peer.write_all(b"m").unwrap();
    drop(peer);
    assert!(!cli.wait("truncated event frame").success());

    let mut cli = start(&["events", "--session", "Build", "--json"]);
    let id = "00000000000000000000000000000001";
    let mut sessions = request("session.list");
    let session = serde_json::to_vec(&json!({"id": id, "name": "Build"})).unwrap();
    frame::write_message(&mut sessions, b'm', &session).unwrap();
    frame::write_frame(&mut sessions, b'x', &[]).unwrap();
    drop(sessions);

    let mut peer = request("server.events");
    frame::write_frame(&mut peer, b'r', &[]).unwrap();
    let forward = json!({
        "kind": "future_event",
        "session": id,
        "extension": {
            "record": [1, true, "details"]
        },
    });
    frame::write_message(
        &mut peer,
        b'm',
        &serde_json::to_vec_pretty(&forward).unwrap(),
    )
    .unwrap();
    let renamed = json!({
        "kind": "session_renamed",
        "session": id,
        "name": "Build 2",
        "extension": true,
    });
    frame::write_message(&mut peer, b'm', &serde_json::to_vec(&renamed).unwrap()).unwrap();
    drop(peer);

    assert!(cli.wait("future event and clean disconnect").success());
    let mut output = String::new();
    cli.0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let records: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records, [forward, renamed]);
}
