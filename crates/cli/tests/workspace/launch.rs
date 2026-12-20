use crate::fixture::{self, Host};
use kade_client::api::{close_id, request_id};
use kade_protocol::api::block::{LaunchOptions, TerminalBinding, TerminalResource};
use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, ClientRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{CloseTarget, UndoSelector};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, SplitAxis, SplitSide, TiledLayout,
    WindowLayout, WindowView,
};
use kade_protocol::{Rejection, RequestId, WindowId, frame};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn restoring_a_tab_title_preserves_its_shells() {
    let host = Host::new();
    let id: WindowId = "a".repeat(32).parse().unwrap();
    let create = fixture::new_tab(id);
    let before = host.tab(&create);
    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id,
        name: Some("Pinned".into()),
    }));
    let reset = ApiRequest::Window(WindowRequest::Rename { id, name: None });
    host.edit(&reset);
    let after = host.tab(&create);
    assert!(after.layout.automatic_name);
    assert_ne!(after.layout.name, "Pinned");
    assert_eq!(after.layout.blocks, before.layout.blocks);
    host.edit(&reset);
    assert_eq!(host.tab(&create).layout.name, after.layout.name);
}

#[test]
fn closed_tab_keeps_its_identity_until_undo() {
    let host = Host::new();
    let id: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let created = host.tab(&fixture::new_tab(id));
    host.edit(&fixture::close_tab(&host.socket, id));

    let adoption = ApiRequest::Window(WindowRequest::Create {
        id,
        layout: WindowLayout {
            name: "An unrelated tab".into(),
            automatic_name: false,
            blocks: vec![host.process("main")],
            tree: TiledLayout::Pane { pane: 0 },
            floating: Vec::new(),
        },
        before: None,
    });
    host.reject(&adoption);

    assert_eq!(
        host.tab(&fixture::resolve_undo(&host, None, UndoSelector::Window(id)).unwrap()),
        created,
        "Undo restored a different tab"
    );
}

#[test]
fn undo_pane_reopens_a_tab_emptied_by_a_move() {
    let host = Host::new();
    let source: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let destination: WindowId = "0123456789abcdef0123456789abcde0".parse().unwrap();
    let close = close_id();

    let first = host.tab(&fixture::new_tab(source)).layout.blocks[0];
    let second = "other-shell".to_owned();
    host.tab(&fixture::split(
        source,
        &second,
        host.process(&host.name(first)),
        SplitAxis::Horizontal,
    ));

    host.tab(&fixture::new_tab(destination));

    host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
        at: host.version(),
        client: None,
        source,
        terminals: vec![host.process(&host.name(first))],
        close,
    }));

    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id: source,
        name: Some("Moved work".into()),
    }));
    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id: destination,
        name: Some("Tab 2".into()),
    }));

    host.tab(&ApiRequest::Block(BlockRequest::Move {
        focus: MoveFocus::Follow,
        request_id: request_id(),
        pane: host.process(&second),
        from: MoveSource::Window(source),
        to: MoveDestination::Split(MoveSplit {
            id: destination,
            anchor: None,
            axis: SplitAxis::Horizontal,
            side: SplitSide::After,
            ratio: None,
        }),
    }));

    let restored = host.tab(&ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Blocks(close),
    }));
    assert_eq!(restored.id, source);
    assert_eq!(restored.layout.blocks, [first]);
    assert_ne!(restored.layout.name, "Tab 2");

    let destination = fixture::catalog_tab(&host.socket, destination).unwrap();
    assert!(
        destination
            .layout
            .blocks
            .contains(&host.blocks([&second])[0])
    );
}

#[test]
fn cli_tab_workflow_keeps_the_same_layout_after_undo() {
    let host = Host::new();
    let command = |args: &[&str]| host.run(args);
    let created: WindowView = serde_json::from_str(&command(&["window", "new"])).unwrap();
    let id = &created.id.to_string();
    let first = &created.layout.blocks[0].to_string();

    let split: WindowView =
        serde_json::from_str(&command(&["window", "split", id, first, "down"])).unwrap();
    assert_eq!(split.layout.blocks.len(), 2);
    assert_eq!(split.layout.blocks[0], created.layout.blocks[0]);
    assert!(matches!(
        split.layout.tree,
        TiledLayout::Split {
            axis: SplitAxis::Vertical,
            ..
        }
    ));

    command(&["window", "rename", id, "Test run"]);
    let listed: WindowView = serde_json::from_str(&command(&["window", "list"])).unwrap();
    assert_eq!(listed.id, created.id);
    assert_eq!(listed.layout.name, "Test run");

    command(&["window", "close", id]);
    assert_eq!(command(&["window", "list"]), "");

    let reply: RestoreReceipt = serde_json::from_str(&command(&["window", "undo", id])).unwrap();
    let [restored] = reply.windows.try_into().unwrap();
    assert_eq!(restored.id, created.id);
    assert_eq!(restored.layout.blocks, split.layout.blocks);
    assert_eq!(restored.layout.tree, split.layout.tree);
}

#[test]
fn hosted_tabs_and_splits_inherit_the_live_shell_directory() {
    let runtime = fixture::private_runtime();
    fs::create_dir(runtime.path().join("split directory")).unwrap();
    let host = Host::start(runtime);
    let created: WindowView = host.json(&["window", "new"]);
    let anchor = &host.name(created.layout.blocks[0]);
    let expected = host.path("split directory");

    let report_dir = |pane: &str, command: &str| {
        host.run(&["send", "--submit", pane, command]);
        fixture::wait_for("shell working directory", || {
            host.run(&["capture", pane])
                .lines()
                .find_map(|line| line.strip_prefix("kade-cwd=").map(str::to_owned))
        })
    };

    let cd = format!(
        "cd '{}' && printf '\\nkade-cwd=%s\\n' \"$PWD\"",
        expected.display()
    );
    assert_eq!(report_dir(anchor, &cd), expected.to_str().unwrap());

    let split: WindowView =
        host.json(&["window", "split", &created.id.to_string(), anchor, "right"]);
    assert_eq!(
        report_dir(
            &split.layout.blocks[1].to_string(),
            "printf '\\nkade-cwd=%s\\n' \"$PWD\""
        ),
        expected.to_str().unwrap()
    );

    let source = created.focus.focused_block_id.to_string();
    let main = fixture::observe(&host.socket)()
        .0
        .process("main")
        .unwrap()
        .block
        .to_string();
    let open = |block: &str, args: &[&str]| {
        let output = host
            .command()
            .env("KADE_BLOCK", block)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let tab: WindowView = serde_json::from_slice(&output.stdout).unwrap();
        report_dir(
            &tab.layout.blocks[0].to_string(),
            "printf '\\nkade-cwd=%s\\n' \"$PWD\"",
        )
    };
    assert_eq!(
        open(&source, &["window", "new"]),
        expected.to_str().unwrap()
    );
    assert_eq!(open(&source, &["window", "new", "--cwd", "/"]), "/");
    host.run(&["session", "new", "Other"]);
    assert_eq!(
        open(&source, &["window", "new", "--session", "Other"]),
        host.root().to_str().unwrap()
    );

    assert_eq!(report_dir("main", &cd), expected.to_str().unwrap());
    assert_eq!(open(&main, &["window", "new"]), expected.to_str().unwrap());
    assert_eq!(
        open(&main, &["window", "new", "--session", "Other"]),
        host.root().to_str().unwrap()
    );

    host.run(&["window", "session", "Other", &created.id.to_string()]);
    assert_eq!(
        open(&source, &["window", "new"]),
        expected.to_str().unwrap()
    );
    host.run(&["window", "session", "--none", &created.id.to_string()]);
    host.run(&["window", "close", &created.id.to_string()]);
    let stale = host
        .command()
        .env("KADE_BLOCK", &source)
        .args(["window", "new"])
        .output()
        .unwrap();
    assert_eq!(stale.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&stale.stderr),
        format!("Error: block target {source:?} not found\n")
    );
}

#[test]
fn cli_opens_tabs_and_splits_with_launch_options() {
    let host = Host::new();
    let directory = host.path("working directory");
    fs::create_dir(&directory).unwrap();
    let cwd = directory.to_str().unwrap();

    let created: WindowView = host.json(&["window", "new", "--cwd", cwd]);
    let anchor = &host.name(created.layout.blocks[0]);
    host.run(&["send", "--submit", anchor, "pwd"]);
    fixture::wait_for("shell working directory", || {
        host.run(&["capture", anchor])
            .lines()
            .any(|line| line == cwd)
            .then_some(())
    });

    let result = directory.join("result");
    let updated: WindowView = host.json(&[
        "window",
        "split",
        &created.id.to_string(),
        anchor,
        "down",
        "--",
        "sh",
        "-c",
        "printf '%s\\n' \"$#\" \"$1\" \"$2\" > result",
        "kade-test",
        "with spaces",
        "",
    ]);

    assert_eq!(updated.layout.blocks.len(), 2);
    host.run(&["wait", &updated.layout.blocks[1].to_string()]);
    assert_eq!(fs::read_to_string(result).unwrap(), "2\nwith spaces\n\n");

    fixture::wait_for("completed command pane to close", || {
        let tab: WindowView = host.json(&["window", "list"]);
        (tab.layout.blocks == created.layout.blocks).then_some(())
    });
}

#[test]
fn cli_rejects_conflicting_targets_and_failed_launches_without_changing_tabs() {
    let host = Host::new();
    let original: WindowView = host.json(&["window", "new", "--label", "Editor"]);
    let id = &original.id.to_string();
    let pane = &host.name(original.layout.blocks[0]);

    let reject = |args: &[&str], reason: &str| {
        let output = host.command().args(args).output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(error.contains(reason), "{args:?}: {error}");
        assert_eq!(
            host.json::<WindowView>(&["window", "list"]),
            original,
            "{args:?}"
        );
    };

    reject(
        &["window", "new", "--session", "a", "--session", "b"],
        "--session",
    );
    reject(&["window", "split", "up", "--split", "left"], "--split");
    reject(
        &["window", "split", id, pane, "--block", pane],
        "Split anchor specified twice",
    );
    reject(
        &["window", "split", id, pane, "--no-session"],
        "--no-session",
    );
    reject(&["window", "new", "--block", pane], "--block");
    reject(&["run", "--percent=50", "pwd"], "--split");
    reject(&["run", "--group-with", pane, "pwd"], "--split");
    reject(&["run", "--block", pane, "pwd"], "--split");

    reject(
        &["run", "--cwd", "/dev/null", "--wait", "--", "pwd"],
        "Cannot use working directory /dev/null",
    );
    reject(
        &["window", "new", "--cwd", "/dev/null"],
        "Cannot use working directory /dev/null",
    );

    let missing = host.path("missing-program");
    reject(
        &["window", "new", "--", missing.to_str().unwrap()],
        "missing-program",
    );
}

#[test]
fn a_cli_split_selects_the_new_block_unless_the_caller_keeps_focus() {
    let host = Host::new();
    let first: WindowView = host.json(&["window", "new"]);
    let id = first.id.to_string();
    let anchor = first.focus.focused_block_id.to_string();
    let split: WindowView = host.json(&["window", "split", &id, &anchor]);
    let selected = split.layout.blocks[1];
    assert_eq!(split.focus.focused_block_id, selected);
    let background: WindowView = host.json(&["window", "split", &id, &anchor, "--focus=false"]);
    assert_eq!(background.focus, split.focus);
    let raw = host.tab(&fixture::split(
        first.id,
        "api",
        host.process(&host.name(first.focus.focused_block_id)),
        SplitAxis::Horizontal,
    ));
    assert_eq!(raw.focus, split.focus);
}

#[test]
fn directed_splits_size_the_new_pane_and_publish_labels_and_focus() {
    let host = Host::new();
    let created: WindowView = host.json(&["window", "new", "--label", "Editor", "--focus"]);
    let anchor = &host.name(created.layout.blocks[0]);
    let catalog =
        || serde_json::from_str::<serde_json::Value>(&host.run(&["api", "catalog"])).unwrap();
    let original = catalog();
    assert_eq!(
        original["focus"]["block_id"],
        created.focus.focused_block_id.to_string()
    );
    assert_eq!(original["terminals"][1]["label"], "Editor");

    for (dir, axis, new_side, percent) in [
        ("left", "x", "a", 30),
        ("right", "x", "b", 70),
        ("up", "y", "a", 30),
        ("down", "y", "b", 70),
        ("best-fit", "x", "b", 70),
    ] {
        let tab: WindowView = host.json(&[
            "window",
            "split",
            &created.id.to_string(),
            anchor,
            dir,
            "--percent",
            "30",
            "--focus=false",
        ]);

        let mut node = serde_json::to_value(tab.layout.tree).unwrap();
        while node["a"]["k"] == "s" || node["b"]["k"] == "s" {
            let side = if node["a"]["k"] == "s" { "a" } else { "b" };
            node = node[side].take();
        }

        assert_eq!(node["d"], axis);
        assert_eq!(node["r"], f64::from(percent) / 100.);
        assert_eq!(node[new_side]["i"], tab.layout.blocks.len() - 1);
    }

    host.run(&["block", "rename", anchor, "Review"]);
    assert_eq!(catalog()["terminals"][1]["label"], "Review");
    host.run(&["block", "rename", anchor, ""]);
    assert!(catalog()["terminals"][1].get("label").is_none());
    assert_eq!(catalog()["focus"], original["focus"]);

    for args in [
        &[
            "window",
            "split",
            &created.id.to_string(),
            anchor,
            "left",
            "--percent",
            "0",
        ][..],
        &["window", "new", "--env", "KADE_TERMINAL=oops"],
        &["window", "new", "--env", "KADE_BLOCK=oops"],
        &["window", "new", "--label", "\n"],
        &["window", "new", "--keep-open"],
    ] {
        assert!(!host.command().args(args).output().unwrap().status.success());
    }

    assert_eq!(catalog()["terminals"].as_array().unwrap().len(), 7);
}
