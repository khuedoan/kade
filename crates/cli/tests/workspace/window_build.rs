//! Create terminal layouts through a live host and its public CLI.

use crate::fixture::{self, Host};
use kade_client::api::{request_id, session_id, window_id};
use kade_protocol::api::block::PaneSplit;
use kade_protocol::api::request::{ApiRequest, WindowRequest};
use kade_protocol::api::session::{SessionCreateReceipt, SessionInfo, SessionScope};
use kade_protocol::api::window::{SplitAnchor, SplitDirection, WindowBuildReceipt, WindowView};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

fn nested(first: &Value, second: &Value, third: &Value) -> String {
    json!({"split": {
        "axis": "x", "ratio": 0.6, "first": {"pane": first},
        "second": {"split": {
            "axis": "y", "ratio": 0.3, "first": {"pane": second}, "second": {"pane": third}
        }}
    }})
    .to_string()
}

#[test]
fn window_build_publishes_nested_layout_once_with_working_terminals() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let previous: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let before = host.version();
    let first = json!({"options": {"focus": false}});
    let second = json!({
        "cwd": "pane-work",
        "argv": [
            "/bin/sh", "-ec",
            "IFS= read -r input; printf '%s:%s' \"$PANE\" \"$input\" > result; IFS= read -r finish"
        ],
        "options": {"env": {"PANE": "middle"}}
    });
    fs::create_dir(host.path("pane-work")).unwrap();
    let layout = nested(&first, &second, &json!({}));
    let key = request_id().to_string();
    let window = window_id();
    let id = window.to_string();
    let args = [
        "window",
        "new",
        "--session",
        "Work",
        "--id",
        &id,
        "--name",
        "Tools",
        "--request-id",
        &key,
        "--layout",
        &layout,
    ];

    let output = host.run(&args);
    let receipt: WindowBuildReceipt = serde_json::from_str(&output).unwrap();
    assert_eq!(receipt.window.window, window);
    assert_eq!(receipt.session, SessionScope::Named(session.id));
    assert_eq!(receipt.version.revision, before.revision + 1);
    let (catalog, windows) = fixture::observe(&host.socket)();
    assert_eq!(catalog.version, receipt.version);
    let [old, added] = windows.as_slice() else {
        panic!("expected the existing and new window");
    };
    assert_eq!(old, &previous);
    assert_eq!(added.id, window);
    assert_eq!(added.session, Some(session.id));
    assert_eq!(added.layout.name, "Tools");
    assert!(!added.focus.is_active);
    assert_eq!(
        added.focus.focused_block_id,
        receipt.window.terminal.process.block
    );
    assert_eq!(
        serde_json::to_value(&added.layout.tree).unwrap(),
        json!({
            "k": "s", "d": "x", "r": 0.6, "a": {"k": "p", "i": 0},
            "b": {"k": "s", "d": "y", "r": 0.3, "a": {"k": "p", "i": 1}, "b": {"k": "p", "i": 2}}
        })
    );
    let terminals: Vec<_> = receipt.window.terminals().collect();
    assert_eq!(terminals.len(), 3);
    for (block, terminal) in added.layout.blocks.iter().zip(&terminals) {
        assert_eq!(*block, terminal.process.block);
        assert_eq!(catalog.terminal(*block).unwrap().session, Some(session.id));
        assert_eq!(host.process(&terminal.name), terminal.process);
    }

    host.run(&["send", "--submit", &terminals[1].name, "message"]);
    fixture::wait_for(
        "the terminal to read input in its working directory",
        || {
            (fs::read_to_string(host.path("pane-work/result")).ok()? == "middle:message")
                .then_some(())
        },
    );
    host.run(&["window", "close", &id]);
    let closed = host.version();
    assert_eq!(host.run(&args), output);
    assert_eq!(host.version(), closed);
    let args = [
        "window",
        "new",
        "--no-session",
        "--request-id",
        &key,
        "--layout",
        &layout,
    ];
    let changed = host.command().args(args).output().unwrap();
    assert!(!changed.status.success(), "{changed:?}");
    assert!(String::from_utf8_lossy(&changed.stderr).contains("different arguments"));
    assert_eq!(host.version(), closed);
}

#[test]
fn window_build_resolves_the_scope_of_the_invoking_pane() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    fs::create_dir(host.path("source")).unwrap();
    fs::create_dir(host.path("override")).unwrap();
    let existing: WindowView =
        host.json(&["window", "new", "--session", "Work", "--cwd", "source"]);
    let build_from_pane = |layout: &str, extra: &[&str]| -> WindowBuildReceipt {
        let output = host
            .command()
            .env("KADE_BLOCK", existing.layout.blocks[0].to_string())
            .args(["window", "new", "--layout", layout])
            .args(extra)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let command = |file: &str| json!({"argv": ["/bin/sh", "-ec", format!("pwd > {file}; IFS= read -r input")]});
    let forced = build_from_pane(
        &json!({"pane": command("forced")}).to_string(),
        &["--no-session"],
    );
    assert_eq!(forced.session, SessionScope::Ungrouped);

    let mut explicit = command("explicit");
    explicit["cwd"] = json!("override");
    let inherited = build_from_pane(&nested(&command("first"), &explicit, &command("last")), &[]);
    assert_eq!(inherited.session, SessionScope::Named(session.id));
    let info: SessionInfo = host.json(&["session", "inspect", "Work", "--json"]);
    assert_eq!(info.active_window, Some(inherited.window.window));
    for marker in ["source/first", "override/explicit", "source/last"] {
        fixture::wait_for(marker, || host.path(marker).exists().then_some(()));
    }
    fixture::wait_for("ungrouped pane to use the host default directory", || {
        host.path("forced").exists().then_some(())
    });
}

#[test]
fn an_inaccessible_live_directory_falls_back_for_splits_tabs_and_layouts() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    let default = runtime.path().join("default");
    let source = runtime.path().join("source");
    for directory in [&config, &default, &source] {
        fs::create_dir_all(directory).unwrap();
    }
    fs::write(
        config.join("config.lua"),
        format!("return {{ terminal = {{ initial_directory = {default:?} }} }}"),
    )
    .unwrap();

    let host = Host::start(runtime);
    let source = source.to_str().unwrap();
    let window: WindowView = host.json(&["window", "new", "--cwd", source]);
    let anchor = window.layout.blocks[0].to_string();
    fs::set_permissions(source, fs::Permissions::from_mode(0o000)).unwrap();

    let report = |pane: &str, file: &str| {
        let marker = host.path(file);
        let command = format!("pwd -P > '{}'", marker.display());
        host.run(&["send", "--submit", pane, &command]);
        fixture::wait_for(file, || {
            let cwd = fs::read_to_string(&marker).ok()?;
            cwd.ends_with('\n').then_some(cwd)
        })
    };
    let split: WindowView = host.json(&["window", "split", "right", "--block", &anchor]);
    assert_eq!(split.layout.blocks[0].to_string(), anchor);
    assert_eq!(
        report(&split.layout.blocks[1].to_string(), "split-cwd").trim_end(),
        default.to_str().unwrap()
    );

    let open = |args: &[&str]| {
        host.command()
            .env("KADE_BLOCK", &anchor)
            .args(args)
            .output()
            .unwrap()
    };
    let tab = open(&["window", "new"]);
    assert!(tab.status.success(), "{tab:?}");
    let tab: WindowView = serde_json::from_slice(&tab.stdout).unwrap();
    assert_eq!(
        report(&tab.layout.blocks[0].to_string(), "tab-cwd").trim_end(),
        default.to_str().unwrap()
    );

    let layout = nested(&json!({}), &json!({"cwd": host.root()}), &json!({}));
    let built = open(&["window", "new", "--layout", &layout]);
    assert!(built.status.success(), "{built:?}");
    let built: WindowBuildReceipt = serde_json::from_slice(&built.stdout).unwrap();
    assert_eq!(built.window.additional_terminals.len(), 2);
    let expected = [&default, host.root(), &default];
    for (index, (pane, expected)) in built.window.terminals().zip(expected).enumerate() {
        let cwd = report(&pane.name, &format!("layout-cwd-{index}"));
        assert_eq!(cwd.trim_end(), expected.to_str().unwrap());
    }

    let before = host.version();
    let invalid = nested(&json!({}), &json!({"cwd": source}), &json!({}));
    let rejected = open(&["window", "new", "--layout", &invalid]);
    assert!(!rejected.status.success(), "{rejected:?}");
    let reason = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        reason.contains(source) && reason.contains("Permission denied"),
        "{reason}"
    );
    assert_eq!(host.version(), before);
}

#[test]
fn window_split_places_a_layout_beside_the_group_in_one_commit() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    fs::create_dir(host.path("anchor-work")).unwrap();
    let window: WindowView = host.json(&[
        "window",
        "new",
        "--session",
        "Work",
        "--label",
        "top",
        "--cwd",
        "anchor-work",
    ]);
    host.run(&[
        "window",
        "split",
        "down",
        "--block",
        "top",
        "--label",
        "bottom",
        "--percent",
        "25",
    ]);
    let before = host.version();
    let request = request_id().to_string();
    let layout = nested(
        &json!({"argv": ["/bin/sh", "-ec", "pwd > split-dir; IFS= read -r input"]}),
        &json!({"options": {"focus": true}}),
        &json!({}),
    );
    let args = [
        "window",
        "split",
        "left",
        "--block",
        "top",
        "--group-with",
        "bottom",
        "--percent",
        "30",
        "--request-id",
        &request,
        "--layout",
        &layout,
    ];
    let receipt: WindowBuildReceipt = host.json(&args);
    assert_eq!(receipt.session, SessionScope::Named(session.id));
    assert_eq!(receipt.version.revision, before.revision + 1);
    assert_eq!(receipt.window.window, window.id);
    assert_eq!(host.json::<WindowBuildReceipt>(&args), receipt);
    let (catalog, windows) = fixture::observe(&host.socket)();
    assert_eq!(catalog.version, receipt.version);
    let [split] = windows.as_slice() else {
        panic!("expected one window")
    };
    let blocks: Vec<_> = receipt
        .window
        .terminals()
        .map(|pane| pane.process.block)
        .collect();
    assert_eq!(split.layout.blocks[2..], blocks);
    assert_eq!(split.focus.focused_block_id, blocks[1]);
    assert_eq!(
        serde_json::to_value(&split.layout.tree).unwrap(),
        json!({
            "k": "s", "d": "x", "r": 0.3,
            "a": {"k": "s", "d": "x", "r": 0.6, "a": {"k": "p", "i": 2},
                "b": {"k": "s", "d": "y", "r": 0.3, "a": {"k": "p", "i": 3}, "b": {"k": "p", "i": 4}}},
            "b": {"k": "s", "d": "y", "r": 0.75, "a": {"k": "p", "i": 0}, "b": {"k": "p", "i": 1}}
        })
    );
    for pane in receipt.window.terminals() {
        assert_eq!(
            catalog.terminal(pane.process.block).unwrap().session,
            Some(session.id)
        );
        assert_eq!(host.process(&pane.name), pane.process);
    }
    fixture::wait_for(
        "a new split pane to use the primary anchor's directory",
        || host.path("anchor-work/split-dir").exists().then_some(()),
    );
}

#[test]
fn window_split_failure_and_stale_retry_keep_the_catalog_unchanged() {
    let host = Host::persistent();
    let window: WindowView = host.json(&["window", "new", "--label", "anchor"]);
    let anchor = host.process(&host.name(window.layout.blocks[0]));
    let key = request_id();
    let command = |last: &Value| {
        ApiRequest::Window(WindowRequest::Split {
            request_id: key,
            target: PaneSplit {
                id: window.id,
                pane: "split-layout".into(),
                anchor: SplitAnchor::Pane(anchor),
                direction: SplitDirection::Down,
                percent: None,
                bounds: None,
            },
            layout: serde_json::from_str(&nested(&json!({}), &json!({}), last)).unwrap(),
        })
    };
    let request = |command: &ApiRequest| {
        fixture::read_records::<WindowBuildReceipt>(fixture::send(&host.socket, command))
    };
    let before = host.run(&["api", "catalog"]);
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let saved = || {
        db.query_row("SELECT snapshot FROM workspaces", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    let checkpoint = saved();

    let invalid = command(&json!({"options": {"env": {"KADE_BLOCK": "wrong"}}}));
    assert!(request(&invalid).unwrap_err().contains("KADE_BLOCK"));
    let missing = command(&json!({"argv": [host.path("missing-program")]}));
    assert!(request(&missing).unwrap_err().contains("missing-program"));
    db.execute_batch(
        "CREATE TRIGGER reject_split BEFORE UPDATE ON workspaces
         BEGIN SELECT RAISE(ABORT, 'split save refused'); END;",
    )
    .unwrap();
    let valid = command(&json!({}));
    assert!(request(&valid).unwrap_err().contains("split save refused"));
    assert_eq!(host.run(&["api", "catalog"]), before);
    assert_eq!(saved(), checkpoint);
    db.execute_batch("DROP TRIGGER reject_split").unwrap();

    let receipt = request(&valid).unwrap();
    assert_eq!(receipt.len(), 1);
    assert!(
        request(&missing)
            .unwrap_err()
            .contains("different arguments")
    );
    host.run(&["window", "close", &window.id.to_string()]);
    let closed = host.version();
    assert_eq!(request(&valid).unwrap(), receipt);
    let ApiRequest::Window(WindowRequest::Split { target, layout, .. }) = valid else {
        unreachable!()
    };
    let stale = ApiRequest::Window(WindowRequest::Split {
        request_id: request_id(),
        target,
        layout,
    });
    drop(request(&stale).unwrap_err());
    assert_eq!(host.version(), closed);
}

#[test]
fn window_build_failure_leaves_the_catalog_and_checkpoint_unchanged() {
    let host = Host::persistent();
    host.run(&["window", "new"]);
    let before = host.version();
    let view = || host.run(&["api", "catalog"]);
    let catalog = view();
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let saved = || {
        db.query_row("SELECT snapshot FROM workspaces", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    let checkpoint = saved();
    let layout = |third: &Value| nested(&json!({}), &json!({}), third);
    let key = request_id().to_string();
    let id = window_id().to_string();
    let run = |layout: &str| {
        host.command()
            .args([
                "window",
                "new",
                "--no-session",
                "--id",
                &id,
                "--request-id",
                &key,
                "--layout",
                layout,
            ])
            .output()
            .unwrap()
    };
    let valid = layout(&json!({}));
    let missing = host.path("missing-program");
    let output = run(&layout(&json!({"argv": [missing]})));
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing-program"));
    assert_eq!(output.stdout, b"");
    assert_eq!(view(), catalog);
    assert_eq!(saved(), checkpoint);

    db.execute_batch(
        "CREATE TRIGGER reject_build BEFORE UPDATE ON workspaces
         BEGIN SELECT RAISE(ABORT, 'window build save failed'); END;",
    )
    .unwrap();
    let output = run(&valid);
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("window build save failed"));
    assert_eq!(output.stdout, b"");
    assert_eq!(view(), catalog);
    assert_eq!(saved(), checkpoint);
    db.execute_batch("DROP TRIGGER reject_build").unwrap();

    let output = run(&valid);
    assert!(output.status.success(), "{output:?}");
    let receipt: WindowBuildReceipt = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt.version.revision, before.revision + 1);
    assert_eq!(host.version(), receipt.version);
    assert_eq!(run(&valid).stdout, output.stdout);

    let absent = session_id().to_string();
    let denied = host
        .command()
        .args(["window", "new", "--session", &absent, "--layout", &valid])
        .output()
        .unwrap();
    assert!(!denied.status.success(), "{denied:?}");
    assert_eq!(denied.stdout, b"");
    assert_eq!(host.version(), receipt.version);
}
