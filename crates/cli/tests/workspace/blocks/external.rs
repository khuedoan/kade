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
