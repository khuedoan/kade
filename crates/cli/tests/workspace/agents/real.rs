//! Run both vendor binaries with synthetic data in a network namespace without interfaces.

use crate::fixture::{self, HOST};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};
use std::{env, fs};
use uuid::Uuid;

const MARKER: &str = "OFFLINE_KADE_CONVERSATION_76040";
const TIMESTAMP: &str = "2026-12-15T18:00:00.000Z";

fn write_transcript(path: &Path, records: &[Value; 2]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("{}\n{}\n", records[0], records[1])).unwrap();
}

fn claude(home: &Path, work: &Path, id: &str) {
    let project = work.to_str().unwrap().replace('/', "-");
    let prompt = Uuid::new_v4().to_string();
    let user = json!({
        "isSidechain":false, "userType":"external", "cwd":work, "sessionId":id,
        "version":"2.1.345", "timestamp":TIMESTAMP, "gitBranch":"main",
        "parentUuid":null, "uuid":prompt, "type":"user",
        "message":{"role":"user","content":"Test offline session restore."}
    });

    let mut answer = user.clone();
    answer["parentUuid"] = json!(prompt);
    answer["uuid"] = json!(Uuid::new_v4().to_string());
    answer["type"] = json!("assistant");
    answer["message"] = json!({
        "id":"msg_fixture", "role":"assistant", "type":"message", "model":"claude-sonnet-4-6",
        "content":[{"type":"text","text":MARKER}], "stop_reason":"end_turn",
        "stop_sequence":null, "usage":{"input_tokens":5,"output_tokens":4}
    });

    write_transcript(
        &home.join(format!(".claude/projects/{project}/{id}.jsonl")),
        &[user, answer],
    );

    let settings = json!({
        "hasCompletedOnboarding":true, "theme":"dark", "lastOnboardingVersion":"2.1.345",
        "customApiKeyResponses":{"approved":["test-key"]},
        "projects":{(work.to_str().unwrap()):{"hasTrustDialogAccepted":true, "hasCompletedProjectOnboarding":true}}
    });
    fs::write(home.join(".claude.json"), settings.to_string()).unwrap();
}

fn pi(home: &Path, work: &Path, id: &str) {
    let project = work
        .strip_prefix("/")
        .unwrap()
        .to_str()
        .unwrap()
        .replace('/', "-");
    let file = format!("{}_{}.jsonl", TIMESTAMP.replace(':', "-"), id);

    write_transcript(
        &home.join(format!(".pi/agent/sessions/--{project}--/{file}")),
        &[
            json!({"type":"session","version":3,"id":id,"timestamp":TIMESTAMP,"cwd":work}),
            json!({
                "type":"message","id":"a41c5df0","parentId":null,"timestamp":TIMESTAMP,
                "message":{"role":"user","content":[{"type":"text","text":MARKER}],"timestamp":1_797_357_600_000_u64}
            }),
        ],
    );
}

fn offline_host(home: &Path, work: &Path, agent: &str) -> Command {
    let key = format!("KADE_TEST_{}", agent.to_uppercase());
    let binary = super::executable(&env::var(key).unwrap_or_else(|_| agent.into()));
    let search =
        fixture::search_path(&[binary.parent().unwrap(), Path::new(HOST).parent().unwrap()]);

    let mut launch = Command::new(HOST);
    launch
        .env_clear()
        .current_dir(work)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("PATH", search)
        .env("LANG", "C.UTF-8")
        .env("SHELL", "/bin/sh")
        .env("ENV", "/dev/null")
        .env("PS1", "KADE_TEST_PROMPT$ ")
        .env("ZDOTDIR", home)
        .env("XDG_RUNTIME_DIR", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("PI_OFFLINE", "1")
        .env("PI_SKIP_VERSION_CHECK", "1")
        .env("PI_TELEMETRY", "0")
        .env("PI_PACKAGE_DIR", binary.parent().unwrap())
        .env("ANTHROPIC_API_KEY", "test-key")
        .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:1")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");

    launch
}

#[test]
#[ignore = "requires the installed Claude Code and Pi binaries and a private network namespace"]
fn offline_conversations() {
    let interfaces = fs::read_to_string("/proc/net/dev").unwrap();
    assert!(
        interfaces
            .lines()
            .skip(2)
            .all(|row| row.trim().starts_with("lo:")),
        "Run just test-agents to isolate these agents from the network"
    );

    for agent in ["claude", "pi"] {
        let runtime = fixture::private_runtime();
        let home = runtime.path();
        let socket = home.join("tty.sock");
        let work = home.join("project");
        fs::create_dir(&work).unwrap();

        let id = Uuid::new_v4().to_string();
        let (invoke, quit, expected) = if agent == "claude" {
            claude(home, &work, &id);
            (
                format!("claude --resume {id} --model sonnet"),
                "/exit",
                json!(["--resume", id, "--model", "sonnet"]),
            )
        } else {
            pi(home, &work, &id);
            (
                format!("pi --session {id}"),
                "/quit",
                json!(["--session", id]),
            )
        };

        let command = || offline_host(home, &work, agent);
        assert!(
            command()
                .args(["skill", "setup", "--agent", agent])
                .status()
                .unwrap()
                .success()
        );

        let conversation = || {
            fixture::wait_for("the synthetic conversation", || {
                fixture::run(&socket, &["capture", "main", "--screen"])
                    .contains(MARKER)
                    .then_some(())
            });

            let hint: Value = serde_json::from_str(&super::wait_for_hint(home)).unwrap();
            assert_eq!(hint["arguments"], expected);
            assert_eq!(hint["cwd"]["path"], json!(work));
            assert!(hint["transcript"]["path"].is_string());
        };

        let mut host = fixture::ready_host(&mut command(), &socket);
        let send = |text: &str| fixture::run(&socket, &["send", "--submit", "main", text]);
        send(&format!("cd '{}' && {invoke}", work.display()));
        conversation();
        host.stop();

        let mut host = fixture::ready_host(&mut command(), &socket);
        conversation();
        let listing = fixture::run(&socket, &["terminals"]);

        // Claude can interpret a single write ending in a CR as a multiline paste.
        // Wait for the program to show the text before pressing Enter.
        fixture::run(&socket, &["send", "main", quit]);
        let screen = || fixture::run(&socket, &["capture", "main", "--screen"]);
        fixture::wait_for("the agent to display its exit command", || {
            screen().contains(quit).then_some(())
        });

        fixture::run(&socket, &["send-key", "main", "enter"]);
        fixture::wait_for("the restored shell prompt", || {
            screen()
                .trim_end()
                .ends_with("KADE_TEST_PROMPT$")
                .then_some(())
        });

        super::expect_project(home, &socket, &work);
        assert_eq!(fixture::run(&socket, &["terminals"]), listing);

        host.stop();
        println!("PASS {agent} restored the conversation and returned to the same shell");
    }
}
