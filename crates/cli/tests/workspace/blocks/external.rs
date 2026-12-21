use super::{block, rejected};
use crate::events::Watch;
use crate::fixture;
use kade_client::api::{read_event, request_id};
use kade_protocol::api::block::external::{
    ExternalEventSchemas, ExternalFields, ExternalMethods, ExternalName,
};
use kade_protocol::api::block::{BlockDescriptor, BlockMetadata, BlockMethod, ServiceSpec};
use kade_protocol::api::framing::{self, PUBLISHED_PEER};
use kade_protocol::api::request::{ApiRequest, BlockRequest, ServerRequest};
use kade_protocol::frame;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
#[cfg(target_os = "linux")]
use std::io::ErrorKind;
use std::io::{BufReader, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "linux"))]
use std::process::Command;
use std::process::Stdio;
use tempfile::TempDir;

const ARGS: &str = r#"{"count":-7,"enabled":true,"text":"a; $(echo test)"}"#;

struct Host {
    process: fixture::Process,
    socket: PathBuf,
    runtime: TempDir,
}

impl Host {
    fn new() -> Self {
        let runtime = fixture::private_runtime();
        let socket = runtime.path().join("tty.sock");
        let executable = runtime.path().join("provider executable");
        fixture::write_executable(
            &executable,
            include_str!("../../fixtures/executable-provider.sh"),
        );
        let manifest = runtime.path().join("providers.json");
        let mut methods = serde_json::Map::new();
        for method in [
            "bad-event-count",
            "bad-event-fields",
            "bad-event-name",
            "bad-json",
            "bad-type",
            "bad-version",
            "duplicate",
            "emit",
            "descendant",
            "failure",
            "hang",
            "large",
        ] {
            methods.insert(
                method.into(),
                json!({"args":{}, "result":{"accepted":"boolean"}}),
            );
        }
        methods.insert(
            "check".into(),
            json!({
                "args":{"count":"integer","enabled":"boolean","text":"string"},
                "result":{"accepted":"boolean","count":"integer","text":"string"},
            }),
        );
        let contents = json!({
            "version":1,
            "providers":[{
                "name":"test-checker",
                "executable":executable,
                "methods":methods,
                "events":{"updated":{"count":"integer"}},
            }],
        });
        fs::write(&manifest, serde_json::to_vec(&contents).unwrap()).unwrap();
        let process = fixture::ready_host(
            fixture::cli(&socket)
                .env("SHELL", "/bin/sh")
                .env("ENV", "/dev/null")
                .env_remove("BASH_ENV")
                .env("KADE_PROVIDER_TEST_SECRET", "host")
                .env("KADE_PROVIDERS", manifest),
            &socket,
        );
        Self {
            process,
            socket,
            runtime,
        }
    }

    fn published_events(&self) -> BufReader<UnixStream> {
        let mut peer = fixture::connect(&self.socket);
        let grant = json!({"id":vec![7;32],"forward":[],"reverse":[]});
        frame::write_frame(
            &mut peer,
            PUBLISHED_PEER,
            &serde_json::to_vec(&grant).unwrap(),
        )
        .unwrap();
        framing::write_command(
            &mut peer,
            &ApiRequest::Server(ServerRequest::Events { ports: None }),
        )
        .unwrap();
        assert_eq!(frame::read_frame(&mut peer).unwrap(), (b'r', Vec::new()));
        BufReader::new(peer)
    }

    fn create(&self, session: Option<&str>) -> BlockDescriptor {
        let mut args = vec!["block", "new", "--kind", "test-checker"];
        args.extend(session);
        fixture::json(&self.socket, &args)
    }

    fn pid(&self) -> Pid {
        fixture::wait_for("provider PID", || {
            read_pid(&self.runtime.path().join("provider-pid"))
        })
    }

    fn removed(&self, pid: Pid) {
        fixture::wait_for("provider process reaped", || {
            (test_kill_process(pid) == Err(Errno::SRCH)).then_some(())
        });
        fs::remove_file(self.runtime.path().join("provider-pid")).unwrap();
    }

    fn start_hang(&self, id: &str) -> fixture::Process {
        fixture::Process(
            fixture::cli(&self.socket)
                .args(["block", "call", id, "external", "hang"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
}

fn read_pid(path: &Path) -> Option<Pid> {
    let bytes = fs::read_to_string(path).ok()?;
    Pid::from_raw(bytes.trim().parse().ok()?)
}

#[derive(Deserialize)]
struct Discovery {
    kind: String,
    name: String,
    methods: Vec<String>,
    method_schemas: ExternalMethods,
    event_schemas: ExternalEventSchemas,
    streams: Vec<String>,
}

#[test]
fn installed_provider_discovery_calls_and_undo_use_the_cli() {
    let host = Host::new();
    let types = fixture::run(&host.socket, &["block", "types"]);
    let definition: Discovery = types
        .lines()
        .find_map(|line| serde_json::from_str(line).ok())
        .unwrap();
    assert_eq!(definition.kind, "external");
    assert_eq!(definition.name, "test-checker");
    assert_eq!(
        definition.methods,
        definition
            .method_schemas
            .keys()
            .map(ExternalName::as_str)
            .collect::<Vec<_>>()
    );
    assert_eq!(definition.streams, Vec::<String>::new());
    assert_eq!(
        serde_json::to_value(definition.event_schemas).unwrap(),
        json!({"updated":{"count":"integer"}})
    );

    fixture::run(&host.socket, &["session", "new", "Work"]);
    let created = host.create(Some("Work"));
    let BlockMetadata::Service(ServiceSpec::External { name }) = &created.metadata else {
        panic!("expected an installed service");
    };
    assert_eq!(name.as_str(), "test-checker");
    let id = created.block.to_string();
    assert_eq!(block(&host.socket, &id).unwrap()["name"], "test-checker");

    for args in [
        vec!["block", "new", "--kind", "unknown-provider"],
        vec!["block", "new", "--kind", "test-checker", "--port", "8123"],
        vec!["block", "call", &id, "external", "unknown-method"],
        vec!["block", "call", &id, "external", "check"],
        vec![
            "block",
            "call",
            &id,
            "external",
            "check",
            "--args",
            r#"{"count":-7,"enabled":"true","text":"a"}"#,
        ],
        vec![
            "block",
            "call",
            &id,
            "external",
            "check",
            "--args",
            r#"{"count":-7,"count":0,"enabled":true,"text":"a"}"#,
        ],
        vec!["block", "call", &id, "stat"],
        vec!["block", "stream", &id, "connect"],
    ] {
        rejected(&host.socket, &args);
    }
    assert!(!host.runtime.path().join("provider-pid").exists());

    let call = ["block", "call", &id, "external", "check", "--args", ARGS];
    let result: ExternalFields = fixture::json(&host.socket, &call);
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({
            "accepted":true, "count":-7, "text":"a; $(echo test)",
        })
    );
    host.removed(host.pid());

    fixture::run(&host.socket, &["session", "close", "Work"]);
    assert!(block(&host.socket, &id).is_none());
    rejected(&host.socket, &call);
    fixture::run(&host.socket, &["undo"]);
    assert_eq!(fixture::json::<ExternalFields>(&host.socket, &call), result);
    host.removed(host.pid());
    fixture::run(&host.socket, &["block", "close", &id]);
    rejected(&host.socket, &call);
}

#[test]
fn provider_events_follow_the_block_session_and_stay_local() {
    let host = Host::new();
    let work: Value = fixture::json(&host.socket, &["session", "new", "Work"]);
    let work_id = work["id"].as_str().unwrap();
    let review: Value = fixture::json(&host.socket, &["session", "new", "Review"]);
    let review_id = review["id"].as_str().unwrap();
    let block = host.create(Some(work_id)).block.to_string();

    let follow = |id: &str| {
        Watch::start(
            &mut fixture::cli(&host.socket),
            &["events", "-s", id, "--json"],
        )
    };
    let rename = |session: &str, name: &str| {
        fixture::run(&host.socket, &["session", "rename", session, name])
    };
    let ready = |id: &str| {
        let watch = follow(id);
        let mut attempt = 0;
        watch.first(|| {
            attempt += 1;
            rename(id, &format!("Starting {attempt}"));
        });
        rename(id, "Ready");
        fixture::wait_for("ready event", || {
            (watch.next()["name"] == "Ready").then_some(())
        });
        watch
    };
    let work = ready(work_id);
    let review = ready(review_id);

    let mut peer = host.published_events();

    for method in ["bad-event-count", "bad-event-fields", "bad-event-name"] {
        let output = fixture::cli(&host.socket)
            .args(["block", "call", &block, "external", method])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{method}");
        assert!(output.stdout.is_empty(), "{method}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("provider reply events"),
            "{method}: {stderr}"
        );
    }

    let first: Value = fixture::json(&host.socket, &["block", "call", &block, "external", "emit"]);
    assert_eq!(first, json!({"accepted":true}));
    let expected = |session| {
        json!({
            "kind":"provider_event",
            "block":block,
            "session":session,
            "provider":"test-checker",
            "name":"updated",
            "payload":{"count":-7},
        })
    };
    assert_eq!(work.next(), expected(work_id));

    fixture::run(&host.socket, &["block", "assign", &block, review_id]);
    fixture::run(
        &host.socket,
        &[
            "lua",
            "-e",
            r#"
        local next_event = kade.subscribe()
        local result = kade.request {
            op = "block.method", block = kade.args[1],
            request = {method = "external", name = "emit", args = {}}
        }.records[1]
        assert(result.accepted)
        local event = next_event()
        assert(event.kind == "provider_event" and event.name == "updated")
        assert(event.block == kade.args[1] and event.session == kade.args[2])
        assert(event.payload.count == -7 and event.result == nil)
    "#,
            &block,
            review_id,
        ],
    );
    assert_eq!(review.next(), expected(review_id));

    rename(work_id, "Complete");
    let marker = work.next();
    assert_eq!(marker["kind"], "session_renamed");
    assert_eq!(marker["name"], "Complete");
    let remote: Value = serde_json::from_slice(&read_event(&mut peer).unwrap().unwrap()).unwrap();
    assert_eq!(remote, marker);
    work.interrupt();
    review.interrupt();
}

#[test]
fn provider_errors_timeout_and_cancellation_reap_the_child() {
    let mut host = Host::new();
    let id = host.create(None).block.to_string();
    for (method, error) in [
        ("bad-json", "provider reply format"),
        ("bad-type", "provider reply version or fields"),
        ("bad-version", "provider reply version or fields"),
        ("duplicate", "provider reply format"),
        ("failure", "Provider executable failed"),
        ("large", "Provider reply exceeds 16 KiB"),
        ("hang", "Provider call timed out"),
    ] {
        let output = fixture::cli(&host.socket)
            .args(["block", "call", &id, "external", method])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{method}");
        assert!(output.stdout.is_empty(), "{method}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(error), "{method}: {stderr}");
        host.removed(host.pid());
    }

    let mut client = host.start_hang(&id);
    let pid = host.pid();
    client.crash();
    host.removed(pid);

    let mut client = host.start_hang(&id);
    let pid = host.pid();
    fixture::run(&host.socket, &["block", "close", &id]);
    assert!(!client.wait("block close cancels provider").success());
    host.removed(pid);

    let id = host.create(None).block.to_string();
    let mut client = host.start_hang(&id);
    let pid = host.pid();
    host.process.stop();
    assert!(!client.wait("host stop cancels provider").success());
    host.removed(pid);
}

#[test]
fn a_finite_provider_call_rejects_eof_and_extra_input() {
    let host = Host::new();
    let call = ApiRequest::Block(BlockRequest::Method {
        block: host.create(None).block,
        request: BlockMethod::External {
            name: "hang".parse().unwrap(),
            args: serde_json::from_str("{}").unwrap(),
        },
    });

    for input in [None, Some(b'x')] {
        let mut caller = fixture::send(&host.socket, &call);
        let pid = host.pid();
        match input {
            None => caller.shutdown(Shutdown::Write).unwrap(),
            Some(byte) => caller.write_all(&[byte]).unwrap(),
        }
        let error = fixture::read_records::<Value>(caller).unwrap_err();
        assert_eq!(error, "Provider caller disconnected or sent extra input");
        host.removed(pid);
    }
}

#[test]
fn a_successful_provider_stops_its_process_group() {
    let host = Host::new();
    let id = host.create(None).block.to_string();
    let reply: Value = fixture::json(
        &host.socket,
        &["block", "call", &id, "external", "descendant"],
    );
    assert_eq!(reply, json!({"accepted":true}));
    host.removed(host.pid());
    let pid = read_pid(&host.runtime.path().join("descendant-pid")).unwrap();
    let mut descendant = Descendant(Some(pid));
    fixture::wait_for("provider descendant stopped", || {
        process_stopped(pid).then_some(())
    });
    descendant.0 = None;
}

struct Descendant(Option<Pid>);

#[cfg(target_os = "linux")]
fn process_stopped(pid: Pid) -> bool {
    let pid = pid.as_raw_nonzero();
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit_once(')').unwrap().1.starts_with(" Z"),
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}

#[cfg(not(target_os = "linux"))]
fn process_stopped(pid: Pid) -> bool {
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.as_raw_nonzero().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .trim_start()
        .starts_with('Z')
        || test_kill_process(pid) == Err(Errno::SRCH)
}

impl Drop for Descendant {
    fn drop(&mut self) {
        if let Some(pid) = self.0
            && let Err(error) = kill_process(pid, Signal::KILL)
            && error != Errno::SRCH
        {
            eprintln!("Could not stop test provider descendant: {error}");
        }
    }
}

#[test]
fn invalid_executable_manifests_refuse_host_startup() {
    let runtime = fixture::private_runtime();
    let socket = runtime.path().join("tty.sock");
    let manifest = runtime.path().join("providers.json");
    for (version, name, executable, error) in [
        (2, "host-tool", "/bin/sh", "provider manifest version"),
        (1, "dial-tunnel", "/bin/sh", "reserved provider name"),
        (
            1,
            "host-tool",
            "relative",
            "absolute provider executable path",
        ),
    ] {
        let value = json!({
            "version":version,
            "providers":[{
                "name":name,"executable":executable,
                "methods":{"status":{"args":{},"result":{}}},
            }],
        });
        fs::write(&manifest, serde_json::to_vec(&value).unwrap()).unwrap();
        let mut process = fixture::Process(
            fixture::cli(&socket)
                .env("KADE_PROVIDERS", &manifest)
                .args(["host", "--bare"])
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(
            !process
                .wait("invalid provider manifest rejection")
                .success()
        );
        let mut stderr = String::new();
        process
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert!(stderr.contains(error), "{stderr}");
    }
}

#[test]
fn publisher_peers_cannot_discover_or_use_installed_providers() {
    let host = Host::new();
    let created = host.create(None);
    let request = |request| {
        let mut stream = fixture::connect(&host.socket);
        let grant = json!({"id":vec![7;32],"forward":[8123],"reverse":[8123]});
        frame::write_frame(
            &mut stream,
            PUBLISHED_PEER,
            &serde_json::to_vec(&grant).unwrap(),
        )
        .unwrap();
        framing::write_command(&mut stream, &ApiRequest::Block(request)).unwrap();
        stream
    };
    let mut types = request(BlockRequest::Types);
    loop {
        let (tag, bytes) = frame::read_frame(&mut types).unwrap();
        if tag == b'x' {
            break;
        }
        assert_eq!(tag, b'm');
        let info: Value = serde_json::from_slice(&bytes).unwrap();
        assert_ne!(info["kind"], "external");
    }
    let BlockMetadata::Service(ServiceSpec::External { name }) = created.metadata else {
        panic!("expected an installed service");
    };
    for operation in [
        BlockRequest::Create {
            request_id: request_id(),
            session: None,
            provider: ServiceSpec::External { name },
        },
        BlockRequest::Inspect {
            block: created.block,
        },
        BlockRequest::Close {
            block: created.block,
        },
        BlockRequest::Method {
            block: created.block,
            request: BlockMethod::External {
                name: "check".parse().unwrap(),
                args: serde_json::from_str(ARGS).unwrap(),
            },
        },
    ] {
        assert_eq!(frame::read_frame(&mut request(operation)).unwrap().0, b'e');
    }
    assert!(!host.runtime.path().join("provider-pid").exists());
}
