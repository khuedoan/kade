mod groups;

use crate::fixture::{self, Host};
use crate::tabs::pid;
use kade_client::api::request_id;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::request::{ApiRequest, BlockRequest, WindowRequest};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, SplitAxis, SplitRatio, SplitSide, WindowView,
};
use kade_protocol::{ProcessRef, WindowId};
use serde_json::{Value, json};
use std::slice;

#[test]
fn same_tab_moves_keep_indices_and_zoom_and_publish_one_revision() {
    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new"]);
    let id = tab.id.to_string();
    let moving = tab.layout.blocks[0];
    let block = moving.to_string();
    let first: WindowView = host.json(&["window", "split", &id, &block, "right"]);
    let middle = first.layout.blocks[1].to_string();
    let original: WindowView =
        host.json(&["window", "split", &id, &middle, "down", "--percent", "30"]);
    let anchor = original.layout.blocks[2].to_string();
    let name = host.name(moving);
    let before = host.process(&name);
    let original_pid = pid(&host.socket, &name);
    host.run(&["block", "focus", &block, &id, "--zoom"]);

    let mut updates = fixture::observe(&host.socket);
    let mut version = updates().0.version;
    for (direction, percent, axis, ratio, first, second) in [
        ("left", "30", "x", 0.3, 0, 2),
        ("up", "10", "y", 0.1, 0, 2),
        ("right", "90", "x", 0.1, 2, 0),
        ("down", "45", "y", 0.55, 2, 0),
        ("down", "35", "y", 0.65, 2, 0),
    ] {
        let args = [
            "block",
            "move",
            &block,
            &id,
            &id,
            direction,
            "--anchor",
            &anchor,
            "--percent",
            percent,
        ];
        let moved: PlacementReceipt = host.json(&args);
        version.revision += 1;
        assert_eq!(moved.version, version);
        assert_eq!(moved.terminal.process, before);
        assert_eq!(moved.destination.id, tab.id);
        assert_eq!(moved.destination.layout.blocks, original.layout.blocks);
        assert_eq!(moved.destination.focus.zoomed_block_id, Some(moving));
        assert_eq!(moved.destination.focus.focused_block_id, moving);
        assert!(moved.destination.focus.is_active);
        assert_eq!(
            serde_json::to_value(&moved.destination.layout.tree).unwrap(),
            json!({"k":"s","d":"y","r":0.7,"a":{"k":"p","i":1},"b":{
                "k":"s","d":axis,"r":ratio,"a":{"k":"p","i":first},"b":{"k":"p","i":second}
            }})
        );
        let (catalog, tabs) = updates();
        assert_eq!(catalog.version, version);
        assert_eq!(tabs, slice::from_ref(&moved.destination));
        assert_eq!(host.json::<PlacementReceipt>(&args), moved);
    }
    let again: PlacementReceipt = host.json(&["block", "move", &block, &id, &id, "right"]);
    let tree = serde_json::to_value(&again.destination.layout.tree).unwrap();
    assert_eq!(tree["a"]["d"], "x");
    assert_eq!(tree["a"]["a"]["i"], 1);
    assert_eq!(tree["a"]["b"]["i"], 0);
    assert_eq!(pid(&host.socket, &name), original_pid);
}

#[test]
fn moving_a_focused_pane_selects_the_destination_and_leaves_the_source_visible() {
    let host = Host::new();
    let source: WindowView = host.json(&["window", "new"]);
    let destination: WindowView = host.json(&["window", "new"]);
    let from = source.id.to_string();
    let to = destination.id.to_string();
    let original = source.layout.blocks[0].to_string();
    let split: WindowView = host.json(&["window", "split", &from, &original, "right"]);
    let pane = split.layout.blocks[1];
    let moving = pane.to_string();
    let anchor = destination.layout.blocks[0].to_string();
    host.run(&["block", "focus", &moving, &from, "--zoom"]);
    let args = [
        "block",
        "move",
        &moving,
        &from,
        &to,
        "up",
        "--anchor",
        &anchor,
        "--percent",
        "35",
    ];
    let mut updates = fixture::observe(&host.socket);
    let (before, _) = updates();
    let moved: PlacementReceipt = host.json(&args);
    let (after, windows) = updates();
    assert_eq!(before.terminals, after.terminals);
    assert_eq!(before.version.revision + 1, after.version.revision);
    assert_eq!(moved.version, after.version);
    assert_eq!(windows[0].layout, source.layout);
    assert_eq!(windows[0].focus.focused_block_id, source.layout.blocks[0]);
    assert!(!windows[0].focus.is_active);
    assert_eq!(windows[0].focus.zoomed_block_id, None);
    assert_eq!(windows[1], moved.destination);
    assert!(windows[1].focus.is_active);
    assert_eq!(windows[1].focus.focused_block_id, pane);
    assert_eq!(windows[1].focus.zoomed_block_id, None);
    assert_eq!(host.json::<PlacementReceipt>(&args), moved);

    host.run(&["block", "focus", &anchor, &to, "--zoom"]);
    let unfocused: PlacementReceipt = host.json(&["block", "move", &moving, &to, &from, "right"]);
    assert!(!unfocused.destination.focus.is_active);
    assert_eq!(
        unfocused.destination.focus.focused_block_id,
        source.layout.blocks[0]
    );
    assert_eq!(unfocused.terminal.process, moved.terminal.process);
    let active = fixture::catalog_tab(&host.socket, destination.id).unwrap();
    assert!(active.focus.is_active);
    assert_eq!(
        active.focus.zoomed_block_id,
        Some(destination.layout.blocks[0])
    );
}

#[test]
fn a_detached_pane_can_split_a_selected_anchor_without_taking_focus() {
    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new"]);
    let id = tab.id.to_string();
    let first = tab.layout.blocks[0].to_string();
    let split: WindowView = host.json(&["window", "split", &id, &first, "down"]);
    let anchor = split.layout.blocks[1].to_string();
    let detached: TerminalBinding = host.json(&["block", "new"]);
    let block = detached.process.block.to_string();
    let original_pid = pid(&host.socket, &detached.name);
    let key = request_id().to_string();
    let args = [
        "block",
        "place",
        &block,
        &id,
        "left",
        "--anchor",
        &anchor,
        "--percent",
        "30",
        "--request-id",
        &key,
    ];
    let previous = host.version();
    let placed: PlacementReceipt = host.json(&args);
    assert_eq!(placed.version.revision, previous.revision + 1);
    assert_eq!(placed.terminal, detached);
    assert_eq!(placed.destination.focus, split.focus);
    assert_eq!(
        serde_json::to_value(&placed.destination.layout.tree).unwrap()["b"],
        json!({"k":"s","d":"x","r":0.3,"a":{"k":"p","i":2},"b":{"k":"p","i":1}})
    );
    assert_eq!(host.json::<PlacementReceipt>(&args), placed);
    host.run(&["block", "detach", &block, &id]);
    let after_detach = host.version();
    assert_eq!(host.json::<PlacementReceipt>(&args), placed);
    assert_eq!(host.version(), after_detach);
    assert_eq!(fixture::catalog_tab(&host.socket, tab.id).unwrap(), split);
    assert_eq!(pid(&host.socket, &detached.name), original_pid);
}

#[test]
fn a_delayed_move_retry_returns_the_original_reply_after_the_pane_moves_back() {
    let host = Host::new();
    let source: WindowView = host.json(&["window", "new"]);
    let target: WindowView = host.json(&["window", "new"]);
    let from = source.id.to_string();
    let to = target.id.to_string();
    let original = source.layout.blocks[0].to_string();
    let split: WindowView = host.json(&["window", "split", &from, &original, "right"]);
    let pane = split.layout.blocks[1].to_string();
    let id = request_id().to_string();
    let args = [
        "block",
        "move",
        &pane,
        &from,
        &to,
        "left",
        "--request-id",
        &id,
    ];
    let original_reply: PlacementReceipt = host.json(&args);
    let back: PlacementReceipt = host.json(&["block", "move", &pane, &to, &from, "right"]);
    let snapshot = || host.json::<Value>(&["api", "catalog"]);
    let returned = snapshot();
    assert_eq!(host.json::<PlacementReceipt>(&args), original_reply);
    let changed = host
        .command()
        .args([
            "block",
            "move",
            &pane,
            &from,
            &to,
            "up",
            "--request-id",
            &id,
        ])
        .output()
        .unwrap();
    assert!(!changed.status.success());
    assert_eq!(snapshot(), returned);
    let fresh: PlacementReceipt = host.json(&args[..6]);
    assert_eq!(fresh.version.revision, back.version.revision + 1);
    assert_eq!(fresh.terminal, original_reply.terminal);
}

fn request(pane: ProcessRef, from: WindowId, split: MoveSplit) -> ApiRequest {
    ApiRequest::Block(BlockRequest::Move {
        focus: MoveFocus::Follow,
        request_id: request_id(),
        pane,
        from: MoveSource::Window(from),
        to: MoveDestination::Split(split),
    })
}

#[test]
fn a_move_raises_a_minimized_group_only_if_focus_follows() {
    use kade_protocol::api::window::{FloatingBounds, FloatingEdit};

    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new"]);
    let id = tab.id;
    let docked = tab.layout.blocks[0];
    let anchor = host.process(&host.name(docked));
    for name in ["overlay", "moving"] {
        host.tab(&fixture::split(id, name, anchor, SplitAxis::Horizontal));
    }
    let overlay = host.process("overlay");
    let moving = host.process("moving");
    let layer = |edit| host.edit(&ApiRequest::Window(WindowRequest::Layer { id, edit }));
    layer(FloatingEdit::Float {
        pane: overlay,
        bounds: FloatingBounds {
            x: 10,
            y: 20,
            width: 600,
            height: 400,
        },
    });
    let beside = |target: ProcessRef| {
        request(
            moving,
            id,
            MoveSplit {
                id,
                anchor: Some(target.into()),
                axis: SplitAxis::Vertical,
                side: SplitSide::Before,
                ratio: Some(SplitRatio::from_percent(25).unwrap()),
            },
        )
    };
    layer(FloatingEdit::MinimizeAll);
    host.run(&["block", "focus", "moving", &id.to_string(), "--zoom"]);
    let raised = host.tab(&beside(overlay));
    assert_eq!(raised.focus.focused_block_id, moving.block);
    assert_eq!(raised.focus.zoomed_block_id, None);
    assert_eq!(raised.layout.floating[0].splits, [2]);
    assert!(!raised.layout.floating[0].minimized);
    let original = host.version();
    host.reject(&request(
        anchor,
        id,
        MoveSplit {
            id,
            anchor: Some(overlay.into()),
            axis: SplitAxis::Horizontal,
            side: SplitSide::After,
            ratio: None,
        },
    ));
    assert_eq!(host.version(), original);

    host.run(&["block", "focus", "moving", &id.to_string(), "--zoom"]);
    assert_eq!(host.tab(&beside(anchor)).focus.zoomed_block_id, None);
    host.run(&["block", "focus", &docked.to_string(), &id.to_string()]);
    layer(FloatingEdit::MinimizeAll);
    let hidden = host.tab(&beside(overlay));
    assert!(hidden.layout.floating[0].minimized);
    assert_eq!(hidden.focus.focused_block_id, docked);
    assert_eq!(host.tab(&beside(anchor)).focus, hidden.focus);
}

#[test]
fn a_stale_or_conflicting_move_cannot_change_the_layout() {
    let host = Host::new();
    let source: WindowView = host.json(&["window", "new"]);
    let target: WindowView = host.json(&["window", "new"]);
    host.run(&["session", "new", "other"]);
    let foreign: WindowView = host.json(&["window", "new", "--session", "other"]);
    let process = |window: &WindowView| host.process(&host.name(window.layout.blocks[0]));
    let moving = process(&source);
    let anchor = process(&target);
    let split = MoveSplit {
        id: target.id,
        anchor: Some(anchor.into()),
        axis: SplitAxis::Vertical,
        side: SplitSide::After,
        ratio: Some(SplitRatio::try_from(0.345_678).unwrap()),
    };
    let stale = |process: ProcessRef| ProcessRef {
        process: fixture::stale_process().process,
        ..process
    };
    let snapshot = || host.json::<Value>(&["api", "catalog"]);
    let original = snapshot();
    let other = process(&foreign);
    let beside = |id, anchor: Option<ProcessRef>| {
        request(
            moving,
            source.id,
            MoveSplit {
                id,
                anchor: anchor.map(Into::into),
                ..split
            },
        )
    };
    for bad in [
        request(stale(moving), source.id, split),
        request(moving, foreign.id, split),
        beside(target.id, Some(stale(anchor))),
        beside(target.id, Some(other)),
        beside(foreign.id, Some(other)),
        beside(source.id, Some(moving)),
        beside(source.id, None),
    ] {
        host.reject(&bad);
        assert_eq!(snapshot(), original);
    }

    let command = request(moving, source.id, split);
    let moved = host.tab(&command);
    let committed = snapshot();
    let windows = committed["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);
    assert!(windows.iter().all(|tab| tab["id"] != source.id.to_string()));
    let destination = windows
        .iter()
        .find(|tab| tab["id"] == target.id.to_string())
        .unwrap();
    assert_eq!(destination["layout"]["tree"]["r"], 0.345_678);
    assert_eq!(host.tab(&command), moved);
    for conflict in [
        MoveSplit {
            anchor: Some(stale(anchor).into()),
            ..split
        },
        MoveSplit {
            side: SplitSide::Before,
            ..split
        },
        MoveSplit {
            ratio: Some(SplitRatio::HALF),
            ..split
        },
        MoveSplit {
            axis: SplitAxis::Horizontal,
            ..split
        },
    ] {
        host.reject(&request(moving, source.id, conflict));
        assert_eq!(snapshot(), committed);
    }
}

#[test]
fn move_rejects_ambiguous_anchors_and_invalid_percentages() {
    let host = Host::new();
    let source: WindowView = host.json(&["window", "new"]);
    let target: WindowView = host.json(&["window", "new", "--label", "logs"]);
    let moving = source.layout.blocks[0].to_string();
    let from = source.id.to_string();
    let to = target.id.to_string();
    let anchor = target.layout.blocks[0].to_string();
    host.run(&["window", "split", &to, &anchor, "right", "--label", "logs"]);
    let original = host.version();
    for options in [
        &["--anchor", "logs"][..],
        &["--anchor", &anchor, "--anchor", &moving],
        &["--after", &anchor],
        &["--ratio", "35"],
        &["--percent", "100"],
        &["--percent", "0"],
        &["--percent", "0.33"],
    ] {
        let output = host
            .command()
            .args(["block", "move", &moving, &from, &to, "left"])
            .args(options)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{options:?}");
        assert_eq!(output.stdout, [] as [u8; 0]);
        assert_eq!(host.version(), original);
    }
    let placed: PlacementReceipt = host.json(&["block", "move", &moving, &from, &to, "left"]);
    assert_eq!(placed.destination.layout.blocks[0], target.layout.blocks[0]);
    assert_eq!(placed.destination.layout.tree.first_pane(), 2);
}
