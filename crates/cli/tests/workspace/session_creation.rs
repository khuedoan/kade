use super::fixture::{self, Host};
use kade_client::Error as ClientError;
use kade_client::api::{session_id, window_id};
use kade_client::host::Host as ClientHost;
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::ApiRequest;
use kade_protocol::api::session::{SessionCreateReceipt, SessionInfo};
use kade_protocol::api::window::WindowView;
use rusqlite::Connection;
use serde_json::json;
use std::{fs, slice};

#[test]
fn empty_create_retries_return_the_original_receipt_without_changing_the_session() {
    let host = Host::persistent();
    let before = fixture::observe(&host.socket)();
    let id = session_id();
    let session = id.to_string();
    let args = ["session", "new", "Work", "--id", &session];
    let reply = host.run(&args);
    let receipt: SessionCreateReceipt = serde_json::from_str(&reply).unwrap();
    assert_eq!(receipt.id, id);
    assert_eq!(receipt.name, "Work");
    assert_eq!(receipt.version.epoch, before.0.version.epoch);
    assert_eq!(receipt.version.revision, before.0.version.revision + 1);
    assert_eq!(receipt.initial_windows, []);

    let (created, windows) = fixture::observe(&host.socket)();
    assert_eq!(windows, before.1);
    assert_eq!(created.terminals, before.0.terminals);
    assert_eq!(created.sessions, [receipt.clone().into_session()]);
    assert_eq!(created.version, receipt.version);

    let client = ClientHost::socket(&host.socket).unwrap();
    check_empty_window_arguments(&host, &receipt);

    host.run(&["session", "rename", &session, "Renamed"]);
    let renamed = host.version();
    assert_eq!(host.run(&args), reply);
    assert_eq!(host.version(), renamed);
    let view = fixture::observe(&host.socket)().0;
    assert_eq!(view.sessions[0].name, "Renamed");

    host.run(&["session", "close", &session]);
    let closed = host.version();
    assert_eq!(host.run(&args), reply);
    for (name, windows) in [("Different", vec![]), ("Work", vec![json!({})])] {
        let changed = serde_json::from_value(json!({
            "op": "session.create", "id": id, "name": name, "initial_windows": windows
        }))
        .unwrap();
        let error = client
            .workspace_request(&changed)
            .unwrap()
            .created_session()
            .unwrap_err();
        assert!(matches!(error, ClientError::Rejected(_)), "{error}");
        assert!(error.to_string().contains("different arguments"), "{error}");
    }
    assert_eq!(fixture::observe(&host.socket)().0.sessions, []);
    assert_eq!(host.version(), closed);
    host.run(&["session", "undo", &session]);
    let host = host.restart();
    assert_eq!(
        fixture::observe(&host.socket)().0.sessions[0].name,
        "Renamed"
    );
    let before_retry = host.version();
    let retry = host.command().args(args).output().unwrap();
    assert!(!retry.status.success(), "{retry:?}");
    assert!(String::from_utf8_lossy(&retry.stderr).contains("Session ID is reserved"));
    assert_eq!(host.version(), before_retry);
}

fn check_empty_window_arguments(host: &Host, receipt: &SessionCreateReceipt) {
    let id = receipt.id;
    for request in [
        json!({"op": "session.create", "id": id, "name": "Work"}),
        json!({"op": "session.create", "id": id, "name": "Work", "initial_windows": []}),
    ] {
        let stream = host.open(COMMAND, &serde_json::to_vec(&request).unwrap());
        let records = fixture::read_records::<SessionCreateReceipt>(stream).unwrap();
        assert_eq!(records, slice::from_ref(receipt));
    }
}

#[test]
fn session_new_creates_two_windows_in_one_revision_and_restores_their_identity() {
    let host = Host::persistent();
    let before = host.version();
    let session = session_id();
    let session_id = session.to_string();
    let window = window_id();
    let directory = host.path("work");
    fs::create_dir(&directory).unwrap();
    let first = json!({
        "id": window,
        "name": "Editor",
        "cwd": directory,
        "options": {"label": "Editor pane", "env": {"KADE_TEST_VALUE": "correct"}}
    });
    let args = [
        "session",
        "new",
        "Tools",
        "--id",
        &session_id,
        "--window",
        &first.to_string(),
        "--window",
        "{}",
    ];
    let reply = host.run(&args);
    let receipt: SessionCreateReceipt = serde_json::from_str(&reply).unwrap();
    assert_eq!(receipt.id, session);
    assert_eq!(receipt.name, "Tools");
    assert_eq!(receipt.version.epoch, before.epoch);
    assert_eq!(receipt.version.revision, before.revision + 1);
    let windows = check_initial_windows(&host, &receipt);
    let first = &receipt.initial_windows[0];
    assert_eq!(first.window, window);
    host.run(&[
        "send",
        "--submit",
        &first.terminal.name,
        r#"printf '%s' "$KADE_TEST_VALUE" > launch-value"#,
    ]);
    fixture::wait_for("the shell to report its environment and directory", || {
        let value = fs::read(directory.join("launch-value")).ok()?;
        (value == b"correct").then_some(())
    });

    host.run(&["session", "rename", &session_id, "Build"]);
    let renamed = host.version();
    assert_eq!(host.run(&args), reply);
    assert_eq!(host.version(), renamed);
    let changed = host
        .command()
        .args(["session", "new", "Tools", "--id", &session_id])
        .output()
        .unwrap();
    assert!(!changed.status.success(), "{changed:?}");
    assert!(String::from_utf8_lossy(&changed.stderr).contains("different arguments"));
    host.run(&["session", "close", &session_id]);
    let closed = host.version();
    assert_eq!(host.run(&args), reply);
    assert_eq!(host.version(), closed);
    assert_eq!(fixture::observe(&host.socket)().0.sessions, []);
    host.run(&["session", "undo", &session_id]);

    let host = host.restart();
    let (catalog, restored) = fixture::observe(&host.socket)();
    assert_eq!(restored, windows);
    assert_eq!(catalog.sessions[0].id, session);
    assert_eq!(catalog.sessions[0].name, "Build");
    for reply in receipt.initial_windows {
        let terminal = catalog.terminal(reply.terminal.process.block).unwrap();
        assert_eq!(terminal.name, reply.terminal.name);
        assert_eq!(terminal.session, Some(session));
        assert_ne!(
            terminal.process(catalog.version.epoch),
            reply.terminal.process
        );
    }
}

fn check_initial_windows(host: &Host, receipt: &SessionCreateReceipt) -> Vec<WindowView> {
    let (catalog, windows) = fixture::observe(&host.socket)();
    assert_eq!(catalog.version, receipt.version);
    assert_eq!(catalog.sessions, [receipt.clone().into_session()]);
    let session = receipt.id;
    let session_id = session.to_string();
    let [first, second] = receipt.initial_windows.as_slice() else {
        panic!("expected two windows in the receipt");
    };
    let info: SessionInfo = host.json(&["session", "inspect", "--json", &session_id]);
    assert_eq!(info.windows, [first.window, second.window]);
    assert_eq!(info.active_window, Some(second.window));
    for (window, reply) in windows.iter().zip(&receipt.initial_windows) {
        assert_eq!(window.id, reply.window);
        assert_eq!(window.session, Some(session));
        assert_eq!(window.layout.blocks, [reply.terminal.process.block]);
        let terminal = catalog.terminal(window.layout.blocks[0]).unwrap();
        assert_eq!(terminal.session, Some(session));
        assert_eq!(
            terminal.process(catalog.version.epoch),
            reply.terminal.process
        );
    }
    assert_eq!(windows[0].layout.name, "Editor");
    assert_eq!(windows[1].layout.name, "Tab 2");
    assert_eq!(
        catalog
            .terminal(first.terminal.process.block)
            .unwrap()
            .label
            .as_deref(),
        Some("Editor pane")
    );
    windows
}

#[test]
fn two_programs_in_a_nested_layout_receive_input_in_their_own_panes() {
    let host = Host::new();
    for directory in ["left", "right"] {
        fs::create_dir(host.path(directory)).unwrap();
    }
    let pane = |directory: &str, focus| {
        json!({"pane": {
            "cwd": directory,
            "argv": [
                "/bin/sh", "-ec",
                "IFS= read -r input; printf '%s:%s:%s' \"$PANE\" \"$1\" \"$input\" > response; IFS= read -r finish",
                "initial-program", directory
            ],
            "options": {"env": {"PANE": directory}, "focus": focus}
        }})
    };
    let window = json!({"name": "Tools", "layout": {"split": {
        "axis": "x", "ratio": 0.4, "first": pane("left", false),
        "second": {"split": {"axis": "y", "ratio": 0.6,
            "first": pane("right", true), "second": {"pane": {}}
        }}
    }}});
    let before = host.version();
    let receipt: SessionCreateReceipt =
        host.json(&["session", "new", "Build", "--window", &window.to_string()]);
    let [initial] = receipt.initial_windows.as_slice() else {
        panic!("expected one window");
    };
    let (catalog, windows) = fixture::observe(&host.socket)();
    assert_eq!(receipt.version.revision, before.revision + 1);
    assert_eq!(catalog.version, receipt.version);
    let [window] = windows.as_slice() else {
        panic!("expected one published window");
    };
    let terminals: Vec<_> = initial.terminals().collect();
    assert_eq!(window.id, initial.window);
    assert_eq!(window.session, Some(receipt.id));
    assert_eq!(terminals.len(), 3);
    assert_eq!(
        window.layout.blocks,
        terminals
            .iter()
            .map(|t| t.process.block)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        serde_json::to_value(&window.layout.tree).unwrap(),
        json!({"k": "s", "d": "x", "r": 0.4, "a": {"k": "p", "i": 0},
               "b": {"k": "s", "d": "y", "r": 0.6, "a": {"k": "p", "i": 1},
                     "b": {"k": "p", "i": 2}}})
    );
    assert!(window.focus.is_active);
    assert_eq!(window.focus.focused_block_id, terminals[1].process.block);
    let request = catalog.focus.unwrap();
    assert_eq!(request.block_id, terminals[1].process.block);
    assert_eq!(request.revision, receipt.version.revision);

    for (terminal, directory, input) in [
        (terminals[0], "left", "first message"),
        (terminals[1], "right", "second message"),
    ] {
        assert_eq!(host.process(&terminal.name), terminal.process);
        host.run(&["send", "--submit", &terminal.name, input]);
        let expected = format!("{directory}:{directory}:{input}");
        let file = host.path(directory).join("response");
        fixture::wait_for("the program to read its own input", || {
            (fs::read_to_string(&file).ok()? == expected).then_some(())
        });
    }
}

#[test]
fn a_nested_layout_recovers_the_same_windows_and_panes_on_a_new_host_run() {
    let host = Host::persistent();
    let session = session_id();
    let window = window_id();
    let cwd = host.path("work");
    fs::create_dir(&cwd).unwrap();
    let initial = json!({"id": window, "layout": {"split": {
        "axis": "y", "ratio": 0.35, "first": {"pane": {"cwd": cwd}},
        "second": {"split": {"axis": "x", "ratio": 0.7, "first": {"pane": {}},
            "second": {"pane": {"options": {"focus": true, "label": "Selected"}}}
        }}
    }}});
    let request: ApiRequest = serde_json::from_value(json!({
        "op": "session.create", "id": session, "name": "Build", "initial_windows": [initial]
    }))
    .unwrap();
    let create = |client: &ClientHost| {
        client
            .workspace_request(&request)
            .unwrap()
            .created_session()
    };
    let client = ClientHost::socket(&host.socket).unwrap();
    let receipt = create(&client).unwrap();
    let (_, windows) = fixture::observe(&host.socket)();
    fs::remove_dir(cwd).unwrap();
    assert_eq!(create(&client).unwrap(), receipt);
    assert_eq!(host.version(), receipt.version);

    let host = host.restart();
    let (catalog, restored) = fixture::observe(&host.socket)();
    assert_eq!(restored, windows);
    assert_eq!(catalog.sessions, [receipt.clone().into_session()]);
    assert_ne!(catalog.version.epoch, receipt.version.epoch);
    for previous in receipt.initial_windows[0].terminals() {
        let terminal = catalog.terminal(previous.process.block).unwrap();
        assert_eq!(terminal.name, previous.name);
        assert_eq!(terminal.session, Some(session));
        assert_ne!(terminal.process_id, previous.process.process);
    }
    let client = ClientHost::socket(&host.socket).unwrap();
    assert!(matches!(
        client.workspace_request_in_epoch(&request, Some(receipt.version.epoch)),
        Err(ClientError::Workspace(WorkspaceError::Restarted))
    ));
    create(&client).unwrap_err();
    assert_eq!(host.version(), catalog.version);
}

#[test]
fn a_bad_second_launch_and_a_failed_save_leave_the_same_id_free_to_retry() {
    let host = Host::persistent();
    let session = session_id().to_string();
    let first = json!({"id": window_id()}).to_string();
    let window = window_id();
    let layout = |second| {
        json!({"id": window, "layout": {"split": {
            "axis": "x", "ratio": 0.5, "first": {"pane": {"options": {"focus": false}}},
            "second": {"pane": second}
        }}})
        .to_string()
    };
    let second = layout(json!({}));
    let run = |second: &str| {
        host.command()
            .args([
                "session", "new", "Tools", "--id", &session, "--window", &first, "--window", second,
            ])
            .output()
            .unwrap()
    };
    let observe = || serde_json::to_value(fixture::observe(&host.socket)()).unwrap();
    let before = observe();
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let saved = || {
        db.query_row("SELECT snapshot FROM workspaces", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    let checkpoint = saved();

    for invalid in [
        first.clone(),
        layout(json!({"options": {"env": {"KADE_SOCKET": "reserved"}}})),
        layout(json!({"argv": [host.path("program-that-does-not-exist")]})),
    ] {
        let output = run(&invalid);
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"");
        assert_eq!(observe(), before);
        assert_eq!(saved(), checkpoint);
    }

    db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE UPDATE ON workspaces
         BEGIN SELECT RAISE(ABORT, 'initial window save failed'); END;",
    )
    .unwrap();
    let output = run(&second);
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("initial window save failed"));
    assert_eq!(observe(), before);
    assert_eq!(saved(), checkpoint);
    db.execute_batch("DROP TRIGGER fail_save").unwrap();

    let created = run(&second);
    assert!(created.status.success(), "{created:?}");
    let receipt: SessionCreateReceipt = serde_json::from_slice(&created.stdout).unwrap();
    assert_eq!(receipt.version, host.version());
    let info: SessionInfo = host.json(&["session", "inspect", "--json", &session]);
    assert_eq!(info.active_window, Some(receipt.initial_windows[0].window));
    let retry = run(&second);
    assert!(retry.status.success(), "{retry:?}");
    assert_eq!(retry.stdout, created.stdout);
    let changed = run(&layout(json!({"options": {"label": "Changed"}})));
    assert!(!changed.status.success(), "{changed:?}");
    assert!(String::from_utf8_lossy(&changed.stderr).contains("different arguments"));
    assert_eq!(host.version(), receipt.version);
}
