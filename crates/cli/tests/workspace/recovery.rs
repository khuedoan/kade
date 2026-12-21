use crate::fixture::{self, HOST, Process};
use kade_client::terminal::recovery;
use kade_protocol::api::block::TerminalResource;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::terminal::{Address, AttachMode, BOUND};
use kade_protocol::{ErrorCode, Rejection, frame};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn limited_host() -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "ulimit -n 64 && exec \"$@\"", "sh", HOST]);
    command
}

#[test]
fn listener_recovers_without_replacing_the_shell_when_files_run_out() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let log = root.join("host.log");
    let mut host = fixture::ready_host(
        limited_host()
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_STATE_HOME", root)
            .env("KADE_RESUME", "0")
            .env("RUST_LOG", "warn")
            .env("SHELL", "/bin/sh")
            .env("ENV", "/dev/null")
            .current_dir(root)
            .stderr(fs::File::create(&log).unwrap()),
        &socket,
    );
    let main = || {
        fixture::json::<Catalog>(&socket, &["api", "catalog"])
            .process("main")
            .unwrap()
    };
    let original = main();
    let connections: Vec<_> = (0..64)
        .map_while(|_| UnixStream::connect(&socket).ok())
        .collect();
    fixture::wait_for("workspace listener to hit its file limit", || {
        assert!(
            host.0.try_wait().unwrap().is_none(),
            "temporary file limit stopped the server"
        );
        fs::read_to_string(&log)
            .unwrap()
            .contains("listener_backoff")
            .then_some(())
    });
    drop(connections);
    assert_eq!(main(), original);
    host.stop();
}

fn failed_start(root: &Path, limit: bool) -> String {
    use std::io::Read as _;

    let mut command = if limit {
        limited_host()
    } else {
        Command::new(HOST)
    };

    let mut host = Process(
        command
            .env_remove("KADE_RESUME")
            .env("SHELL", "/bin/sh")
            .env("ENV", "/dev/null")
            .env("HOME", root)
            .env("XDG_STATE_HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .current_dir(root)
            .args(["host", "--bare"])
            .env("KADE_SOCKET", root.join("tty.sock"))
            .stderr(Stdio::piped())
            .spawn()
            .expect("start host with a simulated recovery fault"),
    );

    let status = host.wait("host to reject a partial restore");
    assert!(!status.success(), "a partial restore reported success");

    let mut error = String::new();
    host.0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    error
}

fn agent_host(root: &Path) -> (Process, PathBuf, Connection) {
    let socket = root.join("tty.sock");
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let agent = bin.join("pi");
    fixture::write_executable(
        &agent,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > agent-args\necho attempt >> attempts\nread -r line\n",
    );

    let host = fixture::ready_host(
        fixture::cli(&socket)
            .env_remove("KADE_SOCKET")
            .env_remove("KADE_RESUME")
            .env("SHELL", "/bin/sh")
            .env("ENV", "/dev/null")
            .env("PATH", fixture::search_path(&[&bin]))
            .env("RUST_LOG", "warn")
            .stderr(fs::File::create(root.join("host.log")).unwrap()),
        &socket,
    );

    let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    (host, socket, db)
}

fn conversation(db: &Connection) -> String {
    use rusqlite::OptionalExtension as _;

    let transcript: Option<String> = db
        .query_row(
            "SELECT json_extract(command, '$.transcript.path') AS path FROM workspace_hints WHERE path IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .optional()
        .unwrap();

    transcript.map_or_else(
        || "-".to_owned(),
        |path| {
            Path::new(&path)
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        },
    )
}

fn wait_for_conversation(db: &Connection, expected: &str) {
    fixture::wait_for("the signed restart command", || {
        (conversation(db) == expected).then_some(())
    });
}

fn report(socket: &Path, file: &str) {
    fs::write(socket.parent().unwrap().join(file), "session").unwrap();
    fixture::run(
        socket,
        &[
            "send",
            "--submit",
            "main",
            &format!(r#"'{HOST}' skill hook pi "$$" "$PWD" "$PWD/{file}""#),
        ],
    );
}

fn attempt_update(socket: &Path, operation: &str) {
    let mut pane = fixture::attach_stream(socket, AttachMode::Active, "main");

    for _ in 0..2 {
        match operation {
            "replace" => report(socket, "private.jsonl"),
            "clear" | "other" => {
                let pid = if operation == "clear" { "$$" } else { "1" };
                let clear = format!(r#"'{HOST}' skill hook pi "{pid}" "$PWD""#);
                fixture::run(socket, &["send", "--submit", "main", &clear]);
            }
            _ => panic!("unknown signed update {operation}"),
        }
    }

    fixture::run(
        socket,
        &[
            "send",
            "--submit",
            "main",
            r"printf '\033]7501;state=done\007'",
        ],
    );
    fixture::wait_for("both signed updates", || {
        let (op, data) = frame::read_frame(&mut pane).unwrap();
        (op == b'm' && serde_json::from_slice::<Value>(&data).unwrap()["state"] == "done")
            .then_some(())
    });
}

fn failed_update(root: &Path, operation: &str, can_delete: bool) -> (Process, PathBuf, Connection) {
    let (host, socket, db) = agent_host(root);
    report(&socket, "first.jsonl");
    wait_for_conversation(&db, "first");

    db.execute_batch(
        "CREATE TRIGGER fail_update BEFORE INSERT ON workspace_hints
         BEGIN SELECT RAISE(ABORT, 'private database detail'); END;",
    )
    .unwrap();

    if !can_delete {
        db.execute_batch(
            "CREATE TRIGGER fail_delete BEFORE DELETE ON workspace_hints
             BEGIN SELECT RAISE(ABORT, 'private database detail'); END;",
        )
        .unwrap();
    }

    attempt_update(&socket, operation);
    (host, socket, db)
}

#[test]
fn lean_restart_records() {
    let traces = include_str!("../fixtures/restart.tsv");
    assert_eq!(traces.lines().count(), 18);

    for line in traces.lines() {
        let [operation, can_delete, action, before, after, warning]: [&str; 6] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let runtime = fixture::private_runtime();
        let root = runtime.path();
        let (mut host, socket, db) = failed_update(root, operation, can_delete.parse().unwrap());
        assert_eq!(conversation(&db), before, "{line}");
        let catalog: Catalog = fixture::json(&socket, &["api", "catalog"]);
        let block = catalog.process("main").unwrap().block;

        db.execute_batch("DROP TRIGGER fail_update").unwrap();
        if action == "register" {
            report(&socket, "recovered.jsonl");
            wait_for_conversation(&db, after);
        }

        db.execute_batch("DROP TRIGGER IF EXISTS fail_delete")
            .unwrap();
        if action == "retry" {
            wait_for_conversation(&db, after);
        }

        host.stop();
        assert_eq!(conversation(&db), after, "{line}");

        let log = fs::read_to_string(root.join("host.log")).unwrap();
        let count = usize::from(warning.parse::<bool>().unwrap());
        let warnings = log
            .lines()
            .filter(|l| l.contains("restart_record_failed"))
            .collect::<Vec<_>>();
        assert_eq!(warnings.len(), count, "{line}: {log}");
        for warning in warnings {
            assert!(
                warning.contains(&format!("block={block}")),
                "{line}: {warning}"
            );
        }
        assert!(!log.contains("private"), "{line}: {log}");
    }
}

#[test]
fn lean_restart_after_crash() {
    let traces = include_str!("../fixtures/restart-crash.tsv");
    assert_eq!(traces.lines().count(), 12);

    for line in traces.lines() {
        let [operation, shutdown, register, blocked, expected]: [&str; 5] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let runtime = fixture::private_runtime();
        let root = runtime.path();
        let (mut host, socket, db) = failed_update(root, operation, false);
        assert_eq!(conversation(&db), "first", "{line}");

        db.execute_batch("DROP TRIGGER fail_update").unwrap();
        if register.parse().unwrap() {
            report(&socket, "recovered.jsonl");
            wait_for_conversation(&db, "recovered");
        }

        if shutdown.parse().unwrap() {
            host.stop();
        } else {
            host.crash();
        }

        if blocked.parse().unwrap() {
            for _ in 0..2 {
                let error = failed_start(root, false);
                assert!(
                    error.contains("Cannot remove revoked restart commands"),
                    "{line}: {error}"
                );
                assert!(!root.join("attempts").exists());
            }
        }

        db.execute_batch("DROP TRIGGER fail_delete").unwrap();
        let (_host, socket) = fixture::spawn_host(root, true);
        fixture::run(&socket, &["send", "--submit", "main", "touch ready"]);
        fixture::wait_for("the first shell command or a resumed agent", || {
            (root.join("ready").exists() || root.join("attempts").exists()).then_some(())
        });

        if expected == "-" {
            assert!(
                root.join("ready").exists(),
                "A revoked agent started: {line}"
            );
            assert!(!root.join("attempts").exists());
        } else {
            let arguments = fs::read_to_string(root.join("agent-args")).unwrap();
            assert!(
                arguments.contains(&format!("/{expected}.jsonl")),
                "{line}: {arguments}"
            );
        }

        assert_eq!(conversation(&db), "-", "{line}");
    }
}
