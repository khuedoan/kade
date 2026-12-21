mod external;

mod lifetime;
mod service_recovery;
mod services;

use crate::fixture;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::api::request::{ApiRequest, WindowRequest};
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowView;
use serde_json::Value;
use std::array;
use std::path::Path;

fn rejected(socket: &Path, args: &[&str]) {
    let output = fixture::cli(socket).args(args).output().unwrap();
    assert!(!output.status.success(), "{args:?}");
}

fn block(socket: &Path, id: &str) -> Option<Value> {
    fixture::run(socket, &["block", "list"])
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|block| block["block"] == id)
}

#[test]
fn placement_and_session_undo_leave_the_same_shell_running() {
    let runtime = fixture::private_runtime();
    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    let run = |args: &[&str]| fixture::run(&socket, args);
    let group: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let tab: WindowView = fixture::json(&socket, &["window", "new", "--session", "Work"]);
    let ungrouped: WindowView = fixture::json(&socket, &["window", "new"]);
    let terminal: TerminalBinding = fixture::json(&socket, &["block", "new", "Work"]);
    let id = terminal.process.block.to_string();
    let row = block(&socket, &id).unwrap();
    assert_eq!(row["session"], group.id.to_string());
    assert!(row["location"].is_null());

    run(&["send", "--submit", &terminal.name, "token=survived"]);
    rejected(
        &socket,
        &["block", "place", &id, &ungrouped.id.to_string(), "right"],
    );
    run(&["block", "place", &id, &tab.id.to_string(), "right"]);
    assert_eq!(
        block(&socket, &id).unwrap()["location"]["window"],
        tab.id.to_string()
    );
    run(&["block", "close", &id]);
    assert!(block(&socket, &id).is_none());
    run(&["undo"]);
    assert_eq!(fixture::process(&socket, &terminal.name), terminal.process);
    assert_eq!(
        block(&socket, &id).unwrap()["location"]["window"],
        tab.id.to_string()
    );
    rejected(
        &socket,
        &["block", "detach", &id, &ungrouped.id.to_string()],
    );
    run(&["block", "detach", &id, &tab.id.to_string()]);
    run(&["block", "detach", &id, &tab.id.to_string()]);
    run(&["session", "close", "Work"]);
    assert!(block(&socket, &id).is_none());
    run(&["undo"]);
    assert_eq!(block(&socket, &id).unwrap(), row);
    run(&["block", "place", &id, &tab.id.to_string(), "down"]);
    let catalog: Catalog = fixture::json(&socket, &["api", "catalog"]);
    assert_eq!(catalog.process(&terminal.name), Some(terminal.process));
    run(&[
        "send",
        "--submit",
        &terminal.name,
        r#"printf 'token-%s\n' "$token""#,
    ]);
    fixture::wait_for("the original shell keeps its variable", || {
        run(&["capture", &terminal.name])
            .contains("token-survived")
            .then_some(())
    });
}

#[test]
fn closing_a_pane_group_keeps_one_undo_and_never_closes_part_of_an_invalid_group() {
    let host = fixture::Host::persistent();
    let first: WindowView = host.json(&["window", "new"]);
    let second: WindowView = host.json(&["window", "new"]);
    let a = host.name(first.focus.focused_block_id);
    let b = host.name(second.focus.focused_block_id);
    let split: WindowView = host.json(&["window", "split", &first.id.to_string(), &a]);
    let c = host.name(split.focus.focused_block_id);
    let detached: TerminalBinding = host.json(&["block", "new"]);
    let processes = [host.process(&a), host.process(&c)];
    let (before, original) = fixture::observe(&host.socket)();

    for invalid in [
        [&a, &b],
        [&a, &a],
        [&a, &detached.name],
        [&detached.name, &a],
    ] {
        rejected(&host.socket, &["block", "close", invalid[0], invalid[1]]);
    }
    assert_eq!(host.version(), before.version);
    assert_eq!(host.process(&detached.name), detached.process);
    assert_eq!(host.run(&["block", "close", &a, &c]), "");
    let (closed, remaining) = fixture::observe(&host.socket)();
    assert_eq!(closed.version.revision, before.version.revision + 1);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, second.id);
    assert!(closed.process(&a).is_none());
    assert!(closed.process(&c).is_none());
    host.run(&["undo"]);
    assert_eq!(fixture::observe(&host.socket)().1, original);
    assert_eq!([host.process(&a), host.process(&c)], processes);
}

#[test]
fn a_detached_last_pane_retains_its_owner_across_restart() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let group: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let tab: WindowView = fixture::json(&socket, &["window", "new", "--session", "Work"]);
    let catalog: Catalog = fixture::json(&socket, &["api", "catalog"]);
    let pane = &catalog.terminal(tab.layout.blocks[0]).unwrap().name;
    let address = catalog.process(pane).unwrap();
    let id = address.block.to_string();
    fixture::run(&socket, &["block", "detach", &id, &tab.id.to_string()]);
    assert_eq!(fixture::run(&socket, &["window", "list"]), "");
    rejected(&socket, &["session", "delete", &group.id.to_string()]);
    host.stop();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    let restored: Catalog = fixture::json(&socket, &["api", "catalog"]);
    let new = restored.process(pane).unwrap();
    assert_eq!(new.block, address.block);
    assert_ne!(new.process, address.process);
    assert_eq!(
        block(&socket, &id).unwrap()["session"],
        group.id.to_string()
    );
    fixture::run(&socket, &["session", "close", "Work"]);
    assert!(block(&socket, &id).is_none());
    fixture::run(&socket, &["undo"]);
    assert!(block(&socket, &id).unwrap()["location"].is_null());
    fixture::run(&socket, &["block", "close", &id]);
    assert!(block(&socket, &id).is_none());
    fixture::run(&socket, &["session", "delete", &group.id.to_string()]);
}

#[test]
fn clients_share_selection_per_session_and_detached_blocks_have_no_focus() {
    let host = fixture::Host::persistent();
    host.run(&["session", "new", "Work"]);
    let first: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let second: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let other: WindowView = host.json(&["window", "new"]);
    let detached: TerminalBinding = host.json(&["block", "new", "Work"]);
    let block = detached.process.block;
    let id = block.to_string();
    let target = second.id.to_string();
    let read = |window| fixture::catalog_tab(&host.socket, window).unwrap().focus;
    assert!(!read(first.id).is_active);
    assert!(read(second.id).is_active);
    host.run(&[
        "block",
        "focus",
        &first.focus.focused_block_id.to_string(),
        &first.id.to_string(),
    ]);
    assert!(read(first.id).is_active);
    assert!(!read(second.id).is_active);
    rejected(&host.socket, &["block", "focus", &id, &target]);
    host.run(&["block", "place", &id, &target, "right"]);
    rejected(
        &host.socket,
        &["block", "focus", &id, &first.id.to_string()],
    );
    host.run(&["block", "focus", &id, &target, "--zoom"]);
    assert!(!read(first.id).is_active);
    assert!(read(other.id).is_active);
    let focused = read(second.id);
    assert!(focused.is_active);
    assert_eq!(focused.focused_block_id, block);
    assert_eq!(focused.zoomed_block_id, Some(block));
    let host = host.restart();
    let read = |window| fixture::catalog_tab(&host.socket, window).unwrap().focus;
    assert_eq!(read(second.id), focused);
    assert!(!read(first.id).is_active);
    assert!(read(other.id).is_active);
    host.run(&["block", "detach", &id, &target]);
    let remaining = read(second.id);
    assert!(remaining.is_active);
    assert_eq!(remaining.focused_block_id, second.focus.focused_block_id);
    assert_eq!(remaining.zoomed_block_id, None);
    host.run(&["window", "close", &target]);
    assert!(read(first.id).is_active);
}

#[test]
fn transferring_a_window_keeps_the_target_session_selection() {
    let host = fixture::Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let first: WindowView = host.json(&["window", "new"]);
    let target: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let background: WindowView =
        host.json(&["window", "new", "--session", "Work", "--focus=false"]);
    assert!(!background.focus.is_active);
    host.edit(&ApiRequest::Window(WindowRequest::Transfer {
        selection: vec![first.id],
        session: Some(work.id),
    }));
    let window = |id| fixture::catalog_tab(&host.socket, id).unwrap();
    assert_eq!(window(first.id).session, Some(work.id));
    assert!(!window(first.id).focus.is_active);
    assert_eq!(window(target.id), target);
    assert_eq!(window(background.id), background);
}

#[test]
fn closing_or_detaching_returns_to_the_last_visible_selection() {
    let host = fixture::Host::new();
    let windows: [WindowView; 4] = array::from_fn(|_| host.json(&["window", "new"]));
    for index in [0, 2, 1] {
        host.run(&["window", "focus", &windows[index].id.to_string()]);
    }
    for (closed, next) in [(1, 2), (2, 0), (0, 3)] {
        host.run(&["window", "close", &windows[closed].id.to_string()]);
        assert!(
            fixture::catalog_tab(&host.socket, windows[next].id)
                .unwrap()
                .focus
                .is_active
        );
    }

    let window = &windows[3];
    let id = window.id.to_string();
    let split = || {
        let entry: WindowView = host.json(&[
            "window",
            "split",
            &id,
            &window.layout.blocks[0].to_string(),
            "right",
        ]);
        entry.focus.focused_block_id
    };
    let logs = split();
    let build = split();
    assert_ne!(logs, build);
    host.run(&["block", "focus", &build.to_string(), &id, "--zoom"]);
    let other: WindowView = host.json(&["window", "new"]);
    host.run(&["window", "focus", &id]);
    let selected = fixture::catalog_tab(&host.socket, window.id).unwrap();
    assert!(selected.focus.is_active);
    assert_eq!(selected.focus.focused_block_id, build);
    assert_eq!(selected.focus.zoomed_block_id, Some(build));
    assert!(
        !fixture::catalog_tab(&host.socket, other.id)
            .unwrap()
            .focus
            .is_active
    );
    host.run(&["block", "detach", &build.to_string(), &id]);
    let visible = fixture::catalog_tab(&host.socket, window.id).unwrap();
    assert_eq!(visible.focus.focused_block_id, logs);
    assert_eq!(visible.focus.zoomed_block_id, None);
}

#[test]
fn selectors_bind_cli_and_lua_to_one_terminal_process() {
    let host = fixture::Host::new();
    let window: WindowView = host.json(&["window", "new", "--label", "Server logs"]);
    let id = window.focus.focused_block_id.to_string();
    let suffix = &id[16..];

    host.run(&["send", "--submit", "server LOGS", "echo selected-terminal"]);
    fixture::wait_for("block output", || {
        host.run(&["capture", suffix])
            .lines()
            .any(|line| line == "selected-terminal")
            .then_some(())
    });
    let script = r#"
        local block = kade.block("Server logs")
        assert(block:matches(kade.block(kade.args[1]).process))
        assert(block:matches(kade.block(kade.args[2]).process))
    "#;
    host.run(&["lua", "-e", script, suffix, &id]);

    host.run(&["block", "rename", "main", "Server logs"]);
    rejected(&host.socket, &["send", "Server logs", "no input"]);
    host.run(&["block", "rename", suffix, "Other"]);
    let (catalog, _) = fixture::observe(&host.socket)();
    assert_eq!(
        catalog
            .terminal(window.focus.focused_block_id)
            .unwrap()
            .label
            .as_deref(),
        Some("Other")
    );
    assert_eq!(window.layout.blocks, [window.focus.focused_block_id]);
}
