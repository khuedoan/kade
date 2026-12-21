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

#[test]
fn agent_restart_requires_the_saved_block_and_transcript() {
    for change in [
        "UPDATE workspaces SET snapshot = json_set(snapshot, '$.shells[0].block_id', '11111111111111111111111111111111')",
        "UPDATE workspace_hints SET command = json_remove(command, '$.transcript')",
        "UPDATE workspace_hints SET command = json_set(command, '$.transcript', null)",
    ] {
        let runtime = fixture::private_runtime();
        let root = runtime.path();
        let (mut host, socket, db) = agent_host(root);
        report(&socket, "test.jsonl");
        wait_for_conversation(&db, "test");
        host.crash();

        assert_eq!(db.execute(change, []).unwrap(), 1);
        let (_host, socket) = fixture::spawn_host(root, true);
        fixture::run(&socket, &["send", "--submit", "main", "touch ready"]);
        fixture::wait_for("the replacement shell receives input", || {
            assert!(
                !root.join("attempts").exists(),
                "stale restart command executed"
            );
            root.join("ready").exists().then_some(())
        });
        let hints: i64 = db
            .query_row("SELECT count(*) FROM workspace_hints", [], |row| row.get(0))
            .unwrap();
        assert_eq!(hints, 0);
    }
}

#[test]
fn a_pending_clear_applies_only_to_its_socket() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, _, db) = failed_update(root, "clear", false);
    host.crash();
    db.execute_batch("DROP TRIGGER fail_update; DROP TRIGGER fail_delete")
        .unwrap();

    let other = root.join("other.sock");
    db.execute(
        "INSERT INTO workspaces SELECT ?1, snapshot FROM workspaces",
        [other.as_os_str().as_encoded_bytes()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO workspace_hints SELECT ?1, block_id, pid, command FROM workspace_hints",
        [other.as_os_str().as_encoded_bytes()],
    )
    .unwrap();

    let mut other_host = fixture::spawn_host_at(root, &other, Path::new("/bin/sh"), true);
    let attempts = root.join("attempts");
    fixture::wait_for("the other socket resumes the agent", || {
        (fs::read_to_string(&attempts).ok()? == "attempt\n").then_some(())
    });
    assert_eq!(conversation(&db), "first");
    other_host.stop();

    let (_host, socket) = fixture::spawn_host(root, true);
    fixture::run(&socket, &["send", "--submit", "main", "touch ready"]);
    fixture::wait_for("the original shell receives input", || {
        root.join("ready").exists().then_some(())
    });
    assert_eq!(fs::read_to_string(attempts).unwrap(), "attempt\n");
    assert_eq!(conversation(&db), "-");
}

#[test]
fn an_invalid_revocation_file_stops_recovery_before_any_command() {
    use std::os::unix::fs::PermissionsExt as _;

    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, _, db) = failed_update(root, "clear", false);
    host.crash();
    db.execute_batch("DROP TRIGGER fail_delete").unwrap();

    let file = fs::read_dir(root.join("kade"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);

    let pid: u32 = db
        .query_row("SELECT pid FROM workspace_hints", [], |row| row.get(0))
        .unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let block: String = db
        .query_row("SELECT block_id FROM workspace_hints", [], |row| row.get(0))
        .unwrap();
    assert_eq!(saved, json!({block: pid}));

    fs::write(&file, r#"{"main":"private data"}"#).unwrap();
    let error = failed_start(root, false);
    assert!(
        error.contains("Cannot read pending restart deletions"),
        "{error}"
    );
    assert!(!error.contains("private data"));
    assert!(!root.join("attempts").exists());
    assert_eq!(conversation(&db), "first");
}

#[test]
fn a_second_partial_start_cannot_repeat_an_agent_command() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, socket, db) = agent_host(root);
    report(&socket, "test.jsonl");
    wait_for_conversation(&db, "test");

    for n in 1..=16 {
        fixture::run(
            &socket,
            &["window", "new", "--label", &format!("Project {n}")],
        );
    }

    let tabs = fixture::run(&socket, &["window", "list"]);
    host.stop();

    db.execute_batch(
        "
        INSERT INTO workspace_hints
        SELECT socket, json_extract(snapshot, '$.shells[#-1].block_id'), NULL, '{}' FROM workspaces;
        CREATE TRIGGER stop_restore BEFORE DELETE ON workspace_hints WHEN OLD.block_id <> (SELECT json_extract(snapshot, '$.shells[0].block_id') FROM workspaces WHERE socket = OLD.socket)
        BEGIN SELECT RAISE(ABORT, 'test read failure'); END;
    ",
    )
    .unwrap();

    for _ in 0..2 {
        assert!(failed_start(root, false).contains("test read failure"));
        assert_eq!(conversation(&db), "-");
    }

    db.execute_batch("DROP TRIGGER stop_restore").unwrap();
    let (_host, socket) = fixture::spawn_host(root, true);
    assert_eq!(fixture::run(&socket, &["window", "list"]), tabs);
    let attempts = fs::read_to_string(root.join("attempts")).unwrap_or_default();
    assert!(matches!(attempts.as_str(), "" | "attempt\n"), "{attempts}");
}

fn verify_directories(root: &Path, socket: &Path, panes: &[TerminalResource], enter: bool) {
    for (n, pane) in panes.iter().enumerate() {
        let directory = root.join(format!("project {n}"));
        let report = root.join(format!("report-{enter}-{n}"));
        let probe = format!("pwd > '{}'", report.display());
        let command = if enter {
            fs::create_dir(&directory).unwrap();
            format!("cd '{}' && {probe}", directory.display())
        } else {
            probe
        };

        fixture::run(socket, &["send", "--submit", &pane.name, &command]);

        let actual = fixture::wait_for("shell working directory", || {
            fs::read_to_string(&report)
                .ok()
                .filter(|value| !value.is_empty())
        });
        assert_eq!(Path::new(actual.trim()), directory, "{pane:?}");
    }
}

#[test]
fn restart_requires_the_original_block_even_when_the_name_matches() {
    let watch = |socket: &Path, expected: Address| {
        let mut stream = fixture::open_stream(
            socket,
            BOUND,
            &expected.open(AttachMode::Watch, "main").encode(),
        );
        frame::read_frame(&mut stream).unwrap()
    };
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let (op, bytes) = watch(&socket, Address::Lookup);
    assert_eq!(op, BOUND);
    let original = Address::decode(&bytes).unwrap();
    host.stop();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    let recover = |socket: &Path| {
        let catalog: Catalog = fixture::json(socket, &["api", "catalog"]);
        recovery(original, catalog.process("main"))
    };
    assert_eq!(watch(&socket, Address::Bound(original)).0, b'e');
    let (op, bytes) = watch(&socket, Address::Bound(recover(&socket).unwrap()));
    assert_eq!(op, BOUND);
    let restored = Address::decode(&bytes).unwrap();
    assert_eq!(restored.block, original.block);
    assert_ne!(restored.boot, original.boot);
    assert_ne!(restored.process, original.process);

    let other = fixture::private_runtime();
    let (_other, socket) = fixture::spawn_host(other.path(), true);
    assert_eq!(recover(&socket), None);
    let (op, error) = watch(&socket, Address::Bound(original));
    assert_eq!(op, b'e');
    assert_eq!(Rejection::decode(&error).unwrap().code, ErrorCode::Replaced);
}

fn split_first_tab(socket: &Path) -> String {
    let tabs = fixture::run(socket, &["window", "list"]);
    let tab: Value = serde_json::from_str(tabs.lines().next().unwrap()).unwrap();
    let id = tab["id"].as_str().unwrap();
    fixture::run(
        socket,
        &[
            "window",
            "split",
            id,
            tab["layout"]["blocks"][0].as_str().unwrap(),
            "down",
            "--percent",
            "30",
        ],
    );
    id.to_owned()
}

#[test]
fn lean_workspace_recovery_preserves_the_last_layout() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, socket) = fixture::spawn_host(root, true);
    fixture::run(&socket, &["session", "new", "Work"]);

    for n in 1..=16 {
        fixture::run(
            &socket,
            &[
                "window",
                "new",
                "--session",
                "Work",
                "--label",
                &format!("Editor {n}"),
            ],
        );
    }

    let id = split_first_tab(&socket);
    let tabs = fixture::run(&socket, &["window", "list"]);
    let before: Catalog = fixture::json(&socket, &["api", "catalog"]);
    verify_directories(root, &socket, &before.terminals, true);
    host.stop();

    let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    let read = || {
        db.query_row("SELECT snapshot FROM workspaces", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };

    let write = |text: &str| {
        assert_eq!(
            db.execute("UPDATE workspaces SET snapshot=?1", [text])
                .unwrap(),
            1
        );
    };

    let original = read();
    let mut duplicate: Value = serde_json::from_str(&original).unwrap();
    duplicate["shells"][1]["block_id"] = duplicate["shells"][0]["block_id"].clone();
    write(&duplicate.to_string());
    assert!(failed_start(root, false).contains("duplicate saved shell"));
    assert_eq!(read(), duplicate.to_string());
    let mut orphan: Value = serde_json::from_str(&original).unwrap();
    orphan["windows"][0]["layout"]["blocks"][0] = json!("11111111111111111111111111111111");
    write(&orphan.to_string());
    assert!(failed_start(root, false).contains("missing block"));
    assert_eq!(read(), orphan.to_string());
    let trace = include_str!("../fixtures/workspace-recovery.tsv");
    assert_eq!(trace.lines().count(), 6);

    for line in trace.lines() {
        let [case, ready, unchanged]: [&str; 3] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let mut saved: Value = serde_json::from_str(&original).unwrap();
        let message = match case {
            "future" => {
                saved["version"] = json!(999);
                "version"
            }
            "unreadable" => {
                saved["windows"][0]["layout"]["blocks"] = json!({"future": 1});
                "read"
            }
            "missing" => {
                saved["shells"].as_array_mut().unwrap().remove(1);
                "missing"
            }
            "duplicate" => {
                saved["windows"][1]["id"] = saved["windows"][0]["id"].clone();
                "duplicate"
            }
            "partial" => "open files",
            "retry" => "",
            _ => panic!("unknown startup case {case}"),
        };

        let snapshot = saved.to_string();
        write(&snapshot);

        if ready == "true" {
            let (_host, socket) = fixture::spawn_host(root, true);
            assert_eq!(fixture::run(&socket, &["window", "list"]), tabs);
            let after: Catalog = fixture::json(&socket, &["api", "catalog"]);
            assert_ne!(after.version.epoch, before.version.epoch);
            assert_eq!(after.terminals.len(), before.terminals.len());
            for (saved, restored) in before.terminals.iter().zip(&after.terminals) {
                assert_eq!(restored.name, saved.name);
                assert_eq!(restored.block_id, saved.block_id);
                assert_eq!(restored.label, saved.label);
                assert_ne!(restored.process_id, saved.process_id);
            }
            verify_directories(root, &socket, &after.terminals, false);
            fixture::run(&socket, &["window", "rename", &id, "Restored"]);
        } else {
            let error = failed_start(root, case == "partial");
            assert!(error.to_lowercase().contains(message), "{case}: {error}");
        }

        assert_eq!(read() == snapshot, unchanged == "true", "{line}");
    }
}
