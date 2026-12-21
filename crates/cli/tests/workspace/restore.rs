mod commands;

use crate::fixture::{self, Host};
use crate::tabs::adopt_main;
use kade_client::api::request_id;
use kade_protocol::api::block::{PaneSplit, PaneTarget};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, BlockRequest, WindowRequest};
use kade_protocol::api::window::{
    FloatingBounds, FloatingEdit, FloatingPane, MoveDestination, MoveFocus, MoveSource,
    PanePercent, SplitAxis, SplitDirection, WindowView,
};
use kade_protocol::terminal::AttachMode;
use kade_protocol::{ErrorCode, Rejection, WindowId, frame};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;

fn floating_group(host: &Host, id: WindowId, bounds: FloatingBounds) {
    let tab = host.tab(&fixture::new_tab(id));
    let anchor = host.name(tab.layout.blocks[0]);
    let launch = |target| host.tab(&fixture::launch(target));

    for pane in ["notes", "logs"] {
        let tab = launch(PaneTarget::Split(PaneSplit {
            id,
            pane: pane.into(),
            anchor: host.process(&anchor).into(),
            direction: SplitDirection::Right,
            bounds: Some(bounds),
            percent: None,
        }));

        assert!(
            tab.layout
                .floating
                .iter()
                .any(|entry| tab.layout.blocks[usize::from(entry.pane)] == host.blocks([pane])[0])
        );
    }

    let split = launch(PaneTarget::Split(PaneSplit {
        id,
        pane: "diff".into(),
        anchor: host.process("notes").into(),
        direction: SplitDirection::Down,
        percent: Some(PanePercent::try_from(40).unwrap()),
        bounds: None,
    }));
    let floating = split.layout.floating.iter();
    assert_eq!(
        floating.map(|group| 1 + group.splits.len()).sum::<usize>(),
        3
    );
    assert_eq!(split.layout.floating[0].splits, [3]);
}

#[test]
fn floating_layout_survives_restart_and_a_moved_pane_cannot_edit_its_old_tab() {
    let host = Host::persistent();
    let source: WindowId = "12345678123456781234567812345678".parse().unwrap();
    let target: WindowId = "12345678123456781234567812345679".parse().unwrap();
    let bounds = FloatingBounds {
        x: 180,
        y: 120,
        width: 600,
        height: 400,
    };
    floating_group(&host, source, bounds);

    let command = |edit| ApiRequest::Window(WindowRequest::Layer { id: source, edit });
    let edit = |edit| host.edit(&command(edit));

    let moved = FloatingBounds {
        x: 90,
        height: 360,
        ..bounds
    };
    edit(FloatingEdit::Bounds {
        pane: host.process("diff"),
        bounds: moved,
    });

    edit(FloatingEdit::MinimizeAll);
    edit(FloatingEdit::Raise {
        pane: host.process("notes"),
    });

    let expected = [
        FloatingPane {
            splits: Vec::new(),
            pane: 2,
            bounds,
            minimized: true,
        },
        FloatingPane {
            splits: vec![3],
            pane: 1,
            bounds: moved,
            minimized: false,
        },
    ];

    assert_eq!(
        fixture::catalog_tab(&host.socket, source)
            .unwrap()
            .layout
            .floating,
        expected
    );

    let host = host.restart();
    assert_eq!(
        fixture::catalog_tab(&host.socket, source)
            .unwrap()
            .layout
            .floating,
        expected
    );

    let detach = ApiRequest::Block(BlockRequest::Move {
        focus: MoveFocus::Follow,
        request_id: request_id(),
        pane: host.process("notes"),
        from: MoveSource::Window(source),
        to: MoveDestination::NewWindow { id: target },
    });
    let stream = host.open(COMMAND, &serde_json::to_vec(&detach).unwrap());
    let replies = fixture::read_records::<PlacementReceipt>(stream).unwrap();
    let [receipt] = replies.as_slice() else {
        panic!("Expected one move receipt, got {}", replies.len());
    };

    assert_eq!(receipt.destination.layout.blocks, host.blocks(["notes"]));
    assert_eq!(receipt.destination.layout.floating, [] as [FloatingPane; 0]);

    host.reject(&command(FloatingEdit::Bounds {
        pane: host.process("notes"),
        bounds,
    }));
    assert_eq!(
        fixture::catalog_tab(&host.socket, target).unwrap(),
        receipt.destination
    );

    let remaining = FloatingPane {
        pane: 1,
        ..expected[0].clone()
    };
    let promoted = FloatingPane {
        pane: 2,
        splits: Vec::new(),
        bounds: moved,
        minimized: false,
    };

    let source = fixture::catalog_tab(&host.socket, source).unwrap().layout;
    assert_eq!(source.blocks[2], host.blocks(["diff"])[0]);
    assert_eq!(source.floating, [remaining, promoted]);
}

#[test]
fn shutdown_interrupts_resumable_viewers_but_detaches_a_tty_cleanly() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let mut tty = fixture::attach_stream(&socket, AttachMode::Plain, "main");
    let mut desktop = fixture::attach_stream(&socket, AttachMode::Watch, "main");
    fixture::wait_for("both viewers to attach", || {
        fixture::run(&socket, &["terminals"])
            .lines()
            .any(|line| {
                let mut row = line.split('\t');
                row.next() == Some("main") && row.nth(1) == Some("2")
            })
            .then_some(())
    });

    host.stop();
    let last_frame = |stream: &mut UnixStream| loop {
        let (op, data) = frame::read_frame(stream).unwrap();
        if matches!(op, b'x' | b'e') {
            break (op, data);
        }
    };

    assert_eq!(last_frame(&mut tty), (b'x', vec![]));
    let (op, data) = last_frame(&mut desktop);
    assert_eq!(op, b'e');
    assert_eq!(
        Rejection::decode(&data).unwrap().code,
        ErrorCode::AttachmentClosed
    );
}

#[test]
fn named_host_sessions_keep_tab_membership_after_restart() {
    let host = Host::persistent();
    let session: Value = host.json(&["session", "new"]);
    let id = session["id"].as_str().unwrap();
    let automatic = session["name"].as_str().unwrap();
    let words: [&str; 2] = automatic.split_once('-').unwrap().into();
    assert!(
        words
            .iter()
            .all(|word| !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase()))
    );

    let grouped: Value = host.json(&["window", "new", "--session", id]);
    let tab = grouped["id"].as_str().unwrap();
    let shell = grouped["layout"]["blocks"][0].as_str().unwrap();
    assert_eq!(grouped["session"], id);
    host.run(&["session", "rename", id, "Release"]);

    let host = host.restart();
    let sessions: Value = host.json(&["session", "list"]);
    assert_eq!(sessions, json!({"id": id, "name": "Release"}));
    let restored: Value = host.json(&["window", "list"]);
    assert_eq!(restored["id"], tab);
    assert_eq!(restored["session"], id);
    assert_eq!(restored["layout"]["blocks"][0], shell);

    let moved: Value = host.json(&["window", "session", "--none", tab]);
    assert!(moved["session"].is_null());
    assert_eq!(moved["layout"], restored["layout"]);

    host.run(&["session", "delete", id]);
    assert_eq!(host.run(&["session", "list"]), "");
    host.stop();
}

#[test]
fn restart_preserves_only_sessions_left_open_or_restored() {
    let host = Host::persistent();
    let mut tabs = Vec::new();
    for name in ["Closed", "Restored"] {
        host.run(&["session", "new", name]);
        let tab: Value = host.json(&["window", "new", "--session", name]);
        tabs.push(tab);
        host.run(&["session", "close", name]);
    }

    host.run(&["session", "undo", "Restored"]);
    let host = host.restart();

    let session: Value = host.json(&["session", "list"]);
    assert_eq!(session["name"], "Restored");
    let tab: Value = host.json(&["window", "list"]);
    assert_eq!(tab, tabs[1]);

    let (catalog, _) = fixture::observe(&host.socket)();
    let block =
        |index: usize| serde_json::from_value(tabs[index]["layout"]["blocks"][0].clone()).unwrap();
    assert!(catalog.terminal(block(0)).is_none());
    assert!(catalog.terminal(block(1)).is_some());
}

#[test]
fn lower_host_limits_preserve_saved_work() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);

    for name in ["First", "Second"] {
        fixture::run(&socket, &["session", "new", name]);
        fixture::run(&socket, &["window", "new", "--session", name]);
    }

    let sessions = fixture::run(&socket, &["session", "list"]);
    let tabs = fixture::run(&socket, &["window", "list"]);
    let terminal_ids = |socket: &Path| {
        fixture::run(socket, &["terminals"])
            .lines()
            .filter_map(|row| row.split_whitespace().next().map(str::to_owned))
            .collect::<BTreeSet<_>>()
    };
    let terminals = terminal_ids(&socket);
    host.stop();

    let config = runtime.path().join("config/kade");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.lua"),
        "return { workspace = { max_sessions = 1, max_tabs = 1, max_terminals = 1 } }",
    )
    .unwrap();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(fixture::run(&socket, &["session", "list"]), sessions);
    assert_eq!(fixture::run(&socket, &["window", "list"]), tabs);
    assert_eq!(terminal_ids(&socket), terminals);

    fixture::run(&socket, &["session", "close", "Second"]);
    fixture::run(&socket, &["session", "undo", "Second"]);
    assert_eq!(fixture::run(&socket, &["window", "list"]), tabs);
    host.stop();
}

#[test]
fn session_order_and_duplicate_tab_labels_survive_restart() {
    let host = Host::persistent();
    host.run(&["session", "new", "Alpha"]);
    host.run(&["session", "new", "Beta"]);
    let alpha: Value = host.json(&["window", "new", "--session", "Alpha"]);
    let beta: Value = host.json(&["window", "new", "--session", "Beta"]);

    for entry in [&alpha, &beta] {
        assert_eq!(entry["layout"]["name"], "Tab 2");
        host.run(&["window", "rename", entry["id"].as_str().unwrap(), "Build"]);
    }

    host.run(&["session", "order", "Beta", "--before", "Alpha"]);
    let host = host.restart();

    let sessions = host.run(&["session", "list"]);
    let names: Vec<_> = sessions
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["name"].clone())
        .collect();
    assert_eq!(names, [json!("Beta"), json!("Alpha")]);

    for (session, entry) in [("Alpha", alpha), ("Beta", beta)] {
        let restored: Value = host.json(&["window", "list", "--session", session]);
        assert_eq!(restored["id"], entry["id"]);
        assert_eq!(restored["layout"]["blocks"], entry["layout"]["blocks"]);
        assert_eq!(restored["layout"]["name"], "Build");

        let id = restored["id"].as_str().unwrap();
        host.run(&["window", "close", id]);
        let reopened: Value = host.json(&["window", "undo", id]);
        assert_eq!(reopened["windows"], json!([restored]));
    }

    host.stop();
}

#[test]
fn a_saved_split_follows_block_ids_when_terminal_names_trade_places() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, socket) = fixture::spawn_host(root, true);
    let id = "a".repeat(32).parse().unwrap();
    let edit = |command| {
        fixture::workspace_request(&socket, &command)
            .unwrap()
            .unwrap()
    };
    edit(adopt_main(fixture::process(&socket, "main"), id));
    let original = edit(fixture::split(
        id,
        "tests",
        fixture::process(&socket, "main"),
        SplitAxis::Vertical,
    ));
    let (before, _) = fixture::observe(&socket)();
    let first = before.process("main").unwrap();
    let second = before.process("tests").unwrap();
    host.stop();

    let db = rusqlite::Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    db.execute(
        "UPDATE workspaces SET snapshot = json_set(snapshot,
            '$.shells[0].name', 'tests', '$.shells[1].name', 'main')",
        [],
    )
    .unwrap();

    let (mut host, socket) = fixture::spawn_host(root, true);
    let (after, tabs) = fixture::observe(&socket)();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].id, id);
    assert_eq!(tabs[0].layout.tree, original.layout.tree);
    assert_eq!(tabs[0].layout.blocks, [first.block, second.block]);
    for (name, prior) in [("tests", first), ("main", second)] {
        let process = after.process(name).unwrap();
        assert_eq!(process.block, prior.block);
        assert_ne!(process, prior);
    }

    let stale = fixture::split(id, "stale", first, SplitAxis::Vertical);
    fixture::workspace_request(&socket, &stale).unwrap_err();
    assert_eq!(fixture::observe(&socket)().0.version, after.version);
    host.stop();
}

#[test]
fn a_directory_change_survives_a_host_crash_without_a_layout_edit() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, socket) = fixture::spawn_host(root, true);
    let blocked = root.join("blocked");
    let shells = [
        ("project folder", root.join("project folder")),
        ("more", root.join("more")),
        ("before-rename", blocked.clone()),
    ]
    .map(|(name, saved)| {
        let initial = root.join(name);
        fs::create_dir(&initial).unwrap();
        (fixture::detached_shell(&socket), initial, saved)
    });

    fixture::run(&socket, &["send", "--submit", "main", "exit"]);
    fixture::wait_for("the main shell to exit", || {
        let names = fixture::pane_names(&socket);
        names
            .iter()
            .eq(shells.iter().map(|(name, _, _)| name))
            .then_some(())
    });

    for (name, initial, saved) in &shells {
        let command = if initial == saved {
            format!("cd '{}'", initial.display())
        } else {
            format!(
                "cd '{}' && chmod 000 . && mv '{}' '{}'",
                initial.display(),
                initial.display(),
                saved.display()
            )
        };
        fixture::run(&socket, &["send", "--submit", name, &command]);
    }

    let database = rusqlite::Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    fixture::wait_for("all directories to reach disk", || {
        let json: String = database
            .query_row("SELECT snapshot FROM workspaces", [], |row| row.get(0))
            .unwrap();
        let snapshot: Value = serde_json::from_str(&json).unwrap();
        shells
            .iter()
            .enumerate()
            .all(|(index, (name, _, path))| {
                let saved = &snapshot["shells"][index];
                saved["name"] == *name && saved["cwd"] == path.to_str().unwrap()
            })
            .then_some(())
    });
    host.crash();

    let (_host, socket) = fixture::spawn_host(root, true);

    for (name, _, saved) in &shells {
        let output = root.join(format!("{name}-directory"));
        let command = format!("pwd > '{}'", output.display());
        fixture::run(&socket, &["send", "--submit", name, &command]);

        let cwd = fixture::wait_for("the new shell to report its directory", || {
            let cwd = fs::read_to_string(&output).ok()?;
            cwd.ends_with('\n').then_some(cwd)
        });
        let expected = if *saved == blocked { root } else { saved };
        assert_eq!(cwd.trim_end(), expected.to_str().unwrap(), "{name}");
    }
}

fn terminal_output(path: &Path) -> String {
    fixture::wait_for("terminal wrote fixture output", || {
        let value = fs::read_to_string(path).ok()?;
        (!value.is_empty()).then_some(value)
    })
}

fn save_resume_hint(database: &Path, socket: &Path, project: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let hint = json!({"argv": ["/bin/sh"], "cwd": project}).to_string();
    let store = rusqlite::Connection::open(database).unwrap();
    let block: String = store
        .query_row(
            "SELECT json_extract(snapshot, '$.shells[#-1].block_id') FROM workspaces",
            [],
            |row| row.get(0),
        )
        .unwrap();
    store
        .execute(
            "INSERT INTO workspace_hints VALUES (?1, ?2, NULL, ?3)",
            rusqlite::params![
                socket.canonicalize().unwrap().as_os_str().as_bytes(),
                block,
                hint
            ],
        )
        .unwrap();
    block
}

#[test]
fn a_clean_restart_restores_shell_order_layout_and_working_directory() {
    let runtime = fixture::private_runtime();
    let project = runtime.path().join("project");
    fs::create_dir(&project).unwrap();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);

    let workspace = |command: &Value| {
        let bytes = serde_json::to_vec(command).unwrap();
        frame::read_frame(&mut fixture::open_stream(&socket, COMMAND, &bytes)).unwrap()
    };

    let pane_order = || fixture::pane_names(&socket);
    let saved_tab = || serde_json::to_value(&fixture::observe(&socket)().1[0].layout).unwrap();

    let second = fixture::detached_shell(&socket);
    let first_pid = runtime.path().join("first-pid");
    let command = format!(
        "cd '{}' && echo $$ > '{}'",
        project.display(),
        first_pid.display()
    );
    fixture::run(&socket, &["send", "--submit", &second, &command]);
    let first_pid = terminal_output(&first_pid);

    let job = fixture::run(&socket, &["run", "--", "/bin/sh", "-c", "exec sleep 30"]);
    let (catalog, _) = fixture::observe(&socket)();
    let main = catalog.process("main").unwrap().block;
    let tab = json!({
        "name": "Work",
        "blocks": [catalog.process(&second).unwrap().block, main],
        "tree": {"k": "s", "d": "x", "r": 0.65, "a": {"k": "p", "i": 0}, "b": {"k": "p", "i": 1}},
    });
    let mut placement = tab.clone();
    placement["blocks"] = json!([
        fixture::process(&socket, &second),
        fixture::process(&socket, "main")
    ]);
    assert_eq!(
        workspace(&json!({"op": "window.create", "id": "5".repeat(32), "layout": placement})).0,
        b't'
    );
    assert!(pane_order().iter().any(|name| name == job.trim()));
    host.stop();

    let (mut host, _) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(pane_order(), ["main", second.as_str()]);
    assert_eq!(saved_tab(), tab);

    let directory = runtime.path().join("restored-directory");
    let second_pid = runtime.path().join("second-pid");
    let command = format!(
        "pwd > '{}'; echo $$ > '{}'",
        directory.display(),
        second_pid.display()
    );
    fixture::run(&socket, &["send", "--submit", &second, &command]);
    assert_eq!(
        terminal_output(&directory).trim(),
        project.to_str().unwrap()
    );
    assert_ne!(terminal_output(&second_pid), first_pid);

    fixture::run(&socket, &["send", "--submit", &second, "exit"]);
    fixture::wait_for("closed shell left the catalog", || {
        (pane_order() == ["main"]).then_some(())
    });

    let id: WindowId = "33333333333333333333333333333333".parse().unwrap();
    let create = fixture::new_tab(id);
    assert_eq!(workspace(&serde_json::to_value(create).unwrap()).0, b't');

    let database = runtime.path().join("kade/resume.sqlite3");
    let block = save_resume_hint(&database, &socket, &project);
    let close = fixture::close_tab(&socket, id);
    let receipt = fixture::read_close_receipt(fixture::send(&socket, &close)).unwrap();
    assert!(
        matches!(close, ApiRequest::Window(WindowRequest::Close { close, .. }) if close == receipt.close)
    );
    assert_eq!(fixture::observe(&socket)().0.version, receipt.version);
    host.stop();

    let (_host, _) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(pane_order(), ["main"]);

    let store = rusqlite::Connection::open(database).unwrap();
    let mut hints = store
        .prepare("SELECT 1 FROM workspace_hints WHERE block_id = ?1")
        .unwrap();
    assert!(!hints.exists([block]).unwrap());

    let surviving = saved_tab();
    assert_eq!(surviving["blocks"], json!([main]));
    assert_eq!(surviving["tree"], json!({"k": "p", "i": 0}));
}

#[test]
fn restart_restores_pane_labels_without_replaying_focus_or_environment() {
    let host = Host::persistent();
    host.run(&[
        "window",
        "new",
        "--label",
        "Editor",
        "--env",
        "KADE_TEMPORARY=test",
        "--focus",
    ]);

    let host = host.restart();
    let catalog: Value = host.json(&["api", "catalog"]);
    assert!(catalog.get("focus").is_none());
    let pane = &catalog["terminals"][1];
    assert_eq!(pane["label"], "Editor");

    let name = pane["name"].as_str().unwrap();
    host.run(&[
        "send",
        "--submit",
        name,
        r#"echo "value=${KADE_TEMPORARY-unset}""#,
    ]);
    fixture::wait_for("restored shell with default environment", || {
        host.run(&["capture", name])
            .contains("value=unset")
            .then_some(())
    });
}

#[test]
fn restoring_terminal_text_at_shutdown_requires_host_opt_in() {
    for (source, enabled) in [
        ("return {}", false),
        ("return { workspace = { restore_scrollback = true } }", true),
        (
            r#"return { workspace = { restore_scrollback = true }, shortcuts = { bindings = { ["alt+d"] = "Missing command" } } }"#,
            false,
        ),
    ] {
        let runtime = fixture::private_runtime();
        let config = runtime.path().join("config/kade");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("config.lua"), source).unwrap();

        let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
        fixture::run(
            &socket,
            &[
                "send",
                "--submit",
                "main",
                "printf 'previous-%s\\n' session",
            ],
        );
        fixture::wait_for("terminal output", || {
            fixture::run(&socket, &["capture", "main"])
                .contains("previous-session")
                .then_some(())
        });
        host.stop();

        let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
        let output = fixture::run(&socket, &["capture", "main"]);
        assert_eq!(output.contains("previous-session"), enabled, "{output}");
        assert_eq!(output.contains("[Kade restored previous output]"), enabled);
        host.stop();

        fs::write(config.join("config.lua"), "return {}").unwrap();
        let (_host, socket) = fixture::spawn_host(runtime.path(), true);
        assert!(!fixture::run(&socket, &["capture", "main"]).contains("previous-session"));
    }
}

#[test]
fn oversized_saved_history_cannot_block_startup() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.lua"),
        "return { workspace = { restore_scrollback = true } }",
    )
    .unwrap();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(&socket, &["capture", "main"]);
    host.stop();

    let history = format!("discard-me\n{}\nlast-saved-line", "界".repeat(100_000));
    let store = rusqlite::Connection::open(runtime.path().join("kade/resume.sqlite3")).unwrap();
    assert_eq!(
        store
            .execute(
                "UPDATE workspaces SET snapshot = json_set(snapshot, '$.shells[0].scrollback', ?1)",
                [history],
            )
            .unwrap(),
        1
    );
    drop(store);

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    assert_eq!(fixture::pane_names(&socket), ["main"]);

    let output = fixture::run(&socket, &["capture", "main", "--scrollback"]);
    assert!(!output.contains("discard-me"));
    assert!(output.contains("last-saved-line"));
    assert!(output.contains("[Kade restored previous output]"));
    assert!(!output.contains('\u{fffd}'));

    fixture::run(
        &socket,
        &["send", "--submit", "main", "printf 'live-%s\\n' shell"],
    );
    fixture::wait_for("fresh input after restored history", || {
        fixture::run(&socket, &["capture", "main"])
            .contains("live-shell")
            .then_some(())
    });
}

#[test]
fn initial_session_groups_main_only_on_first_start() {
    for fresh in [true, false] {
        let root = fixture::private_runtime();
        let socket = root.path().join("tty.sock");
        if !fresh {
            fixture::spawn_host(root.path(), true).0.stop();
        }

        let start = || {
            let mut host = fixture::Process(
                fixture::cli(&socket)
                    .env_remove("KADE_RESUME")
                    .env("SHELL", "/bin/sh")
                    .arg("host")
                    .spawn()
                    .unwrap(),
            );
            fixture::wait_for("initial workspace", || {
                assert!(host.0.try_wait().unwrap().is_none());
                UnixStream::connect(&socket).ok()
            });
            host
        };
        let mut host = start();
        let sessions = fixture::run(&socket, &["session", "list"]);
        let tabs = fixture::run(&socket, &["window", "list"]);
        if fresh {
            let session: Value = serde_json::from_str(&sessions).unwrap();
            let tab: Value = serde_json::from_str(&tabs).unwrap();
            assert!(session["name"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(tab["session"], session["id"]);
            assert_eq!(
                tab["layout"]["blocks"],
                json!([fixture::observe(&socket)().0.process("main").unwrap().block])
            );
            assert_eq!(tab["layout"]["automatic_name"], true);
        } else {
            assert!(sessions.is_empty() && tabs.is_empty());
        }
        host.stop();

        let mut restarted = start();
        assert_eq!(fixture::run(&socket, &["session", "list"]), sessions);
        assert_eq!(fixture::run(&socket, &["window", "list"]), tabs);
        restarted.stop();
    }
}

#[test]
fn process_exit_during_shutdown_keeps_the_final_saved_layout() {
    use rusqlite::Connection;

    let host = Host::persistent();
    let id = "12345678123456781234567812345678".parse().unwrap();
    let tab = host.tab(&fixture::new_tab(id));
    let (catalog, windows) = fixture::observe(&host.socket)();
    let database = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    database
        .execute_batch(
            "CREATE TABLE saved_layouts (shells INTEGER, windows INTEGER);
             CREATE TRIGGER record_layout AFTER UPDATE ON workspaces BEGIN
                INSERT INTO saved_layouts VALUES (
                    json_array_length(NEW.snapshot, '$.shells'),
                    json_array_length(NEW.snapshot, '$.windows')
                );
             END;",
        )
        .unwrap();

    let host = host.restart();
    let history: Vec<(i64, i64)> = database
        .prepare("SELECT shells, windows FROM saved_layouts")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(history.len() >= 2, "Expected shutdown and startup saves");
    let expected = (
        i64::try_from(catalog.terminals.len()).unwrap(),
        i64::try_from(windows.len()).unwrap(),
    );
    assert!(
        history.iter().all(|&saved| saved == expected),
        "{history:?}"
    );
    let (_, restored) = fixture::observe(&host.socket)();
    assert!(restored.contains(&tab));
}

#[test]
fn explicit_split_percent_limits_survive_restart() {
    let host = Host::persistent();
    let original: WindowView = host.json(&["window", "new"]);
    let tab = original.id.to_string();
    let anchor = original.layout.blocks[0].to_string();
    let outer: WindowView =
        host.json(&["window", "split", &tab, &anchor, "right", "--percent", "1"]);
    let right = outer.layout.blocks[1].to_string();
    assert_eq!(serde_json::to_value(&outer.layout.tree).unwrap()["r"], 0.99);

    let nested: WindowView =
        host.json(&["window", "split", &tab, &anchor, "up", "--percent", "99"]);
    let moving = nested.layout.blocks[2].to_string();
    assert_eq!(
        serde_json::to_value(&nested.layout.tree).unwrap()["a"]["r"],
        0.99
    );

    host.run(&["block", "focus", &anchor, &tab, "--zoom"]);
    for (percent, first_share) in [("1", 0.99), ("99", 0.01)] {
        let moved: PlacementReceipt = host.json(&[
            "block",
            "move",
            &moving,
            &tab,
            &tab,
            "down",
            "--anchor",
            &anchor,
            "--percent",
            percent,
        ]);
        let tree = serde_json::to_value(&moved.destination.layout.tree).unwrap();
        assert_eq!(tree["r"], 0.99);
        assert_eq!(tree["a"]["r"], first_share);
        assert_eq!(tree["a"]["a"]["i"], 0);
        assert_eq!(tree["a"]["b"]["i"], 2);
        assert_eq!(
            moved.destination.focus.focused_block_id,
            original.layout.blocks[0]
        );
        assert_eq!(
            moved.destination.focus.zoomed_block_id,
            Some(original.layout.blocks[0])
        );
    }

    for (percent, first_share) in [("1", 0.01), ("99", 0.99)] {
        host.run(&["window", "resize-divider", &tab, &anchor, &right, percent]);
        let current = fixture::catalog_tab(&host.socket, original.id).unwrap();
        assert_eq!(
            serde_json::to_value(&current.layout.tree).unwrap()["r"],
            first_share
        );
    }
    let saved = fixture::catalog_tab(&host.socket, original.id).unwrap();
    let host = host.restart();
    let restored = fixture::catalog_tab(&host.socket, original.id).unwrap();
    assert_eq!(restored.layout, saved.layout);
    let tree = serde_json::to_value(&restored.layout.tree).unwrap();
    assert_eq!(tree["r"], 0.99);
    assert_eq!(tree["a"]["r"], 0.01);
}
