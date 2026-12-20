use crate::fixture::{self, Host};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::request::{ApiRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::{SessionCreateReceipt, SessionScope};
use kade_protocol::api::window::{FloatingBounds, FloatingEdit, WindowView};
use serde_json::{Value, json};

#[test]
fn relative_pane_focus_uses_layout_order_and_keeps_zoom_at_an_edge() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let tab: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let id = tab.id.to_string();
    let left = tab.layout.blocks[0];
    let split: WindowView = host.json(&["window", "split", &id, &left.to_string(), "right"]);
    let top = split.focus.focused_block_id;
    let split: WindowView = host.json(&["window", "split", &id, &top.to_string(), "down"]);
    let bottom = split.focus.focused_block_id;

    host.run(&["block", "focus", &bottom.to_string(), "--zoom"]);
    let before = host.version();
    let receipt: CatalogVersion = host.json(&["focus", "next"]);
    assert_eq!(receipt, before);
    let active = || fixture::catalog_tab(&host.socket, tab.id).unwrap().focus;
    assert_eq!(active().zoomed_block_id, Some(bottom));
    let mut expected = before;
    for (args, target) in [
        (&["next", "--wrap"][..], left),
        (&["right"], top),
        (&["down"], bottom),
        (&["down", "--wrap"], top),
        (&["up", "--wrap"], bottom),
        (&["left"], left),
        (&["prev", "--wrap"], bottom),
        (&["prev"], top),
        (&["prev"], left),
    ] {
        let mut cmd = vec!["focus", "-s", "Work"];
        cmd.extend_from_slice(args);
        let receipt: CatalogVersion = host.json(&cmd);
        expected.revision += 1;
        assert_eq!(receipt, expected, "{cmd:?}");
        assert_eq!(active().focused_block_id, target, "{cmd:?}");
        assert_eq!(active().zoomed_block_id, None, "{cmd:?}");
    }
    let request = json!({"op":"session.focus_direction","id":session.id,"direction":"left"});
    let result: Value = host.json(&["api", "request", &request.to_string()]);
    assert_eq!(result["records"], json!([expected]));
    assert_eq!(host.version(), expected);
}

#[test]
fn window_steps_stay_in_the_named_session_and_preserve_each_selection() {
    let host = Host::persistent();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let first: WindowView = host.json(&["window", "new", "--session", "Work"]);
    host.run(&["window", "rename", &first.id.to_string(), "next"]);
    let pane = first.focus.focused_block_id;
    host.run(&["block", "rename", &pane.to_string(), "prev"]);
    host.run(&["block", "focus", "prev", "--zoom"]);
    host.run(&["session", "new", "Other"]);
    let other: WindowView = host.json(&["window", "new", "--session", "Other"]);
    let second: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let before = host.version();
    let unchanged: CatalogVersion = host.json(&["focus", "next-window", "--session", "Work"]);
    assert_eq!(unchanged, before);
    for (args, expected) in [
        (&["next-window", "--wrap"][..], first.id),
        (&["prev-window"], first.id),
        (&["prev-window", "--wrap"], second.id),
        (&["prev-window"], first.id),
        (&["next-window"], second.id),
    ] {
        let mut cmd = vec!["focus", "-s", "work"];
        cmd.extend_from_slice(args);
        host.run(&cmd);
        let active: WindowView = host.json(&["window", "inspect", "-s", "Work", "--json"]);
        assert_eq!(active.id, expected, "{cmd:?}");
        assert_eq!(
            fixture::catalog_tab(&host.socket, other.id),
            Some(other.clone())
        );
    }
    host.run(&["window", "focus", "next"]);
    let selected = fixture::catalog_tab(&host.socket, first.id).unwrap();
    assert!(selected.focus.is_active);
    assert_eq!(selected.focus.zoomed_block_id, Some(pane));
    let output = host
        .command()
        .env("KADE_BLOCK", pane.to_string())
        .args(["focus", "next-window"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let host = host.restart();
    let active: WindowView =
        host.json(&["window", "inspect", "-s", &work.id.to_string(), "--json"]);
    assert_eq!(active.id, second.id);
    assert_eq!(
        fixture::catalog_tab(&host.socket, first.id)
            .unwrap()
            .focus
            .zoomed_block_id,
        Some(pane)
    );
}

#[test]
fn a_missing_empty_or_ambiguous_session_cannot_change_focus() {
    let host = Host::new();
    let work: SessionCreateReceipt =
        host.json(&["session", "new", "Work", "--window", "{}", "--window", "{}"]);
    host.run(&["session", "new", "Empty"]);
    host.run(&["session", "new", "Work"]);
    let before = host.version();
    for args in [
        &["focus", "prev-window"][..],
        &["focus", "prev-window", "-s", "Work"],
        &["focus", "next", "-s", "Empty"],
        &["focus", "next", "--ungrouped"],
        &["focus", "left", "-s", "Unknown"],
        &["focus", "left", "-s", "ffffffffffffffffffffffffffffffff"],
        &["focus", "up", "--wrap", "-s", "Empty"],
        &["focus", "best-fit", "-s", "Work"],
    ] {
        let output = host.command().args(args).output().unwrap();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(host.version(), before);
    }

    let session = work.id.to_string();
    let first = work.initial_windows[0].window;
    let second = work.initial_windows[1].window;
    let previous = || {
        host.run(&["focus", "prev-window", "-s", &session]);
        host.json::<WindowView>(&["window", "inspect", "-s", &session, "--json"])
            .id
    };
    assert_eq!(previous(), first);
    host.run(&[
        "window",
        "move",
        &second.to_string(),
        "--before",
        &first.to_string(),
    ]);
    assert_eq!(previous(), second);
}

#[test]
fn ungrouped_focus_steps_stay_in_scope_and_survive_reload() {
    let host = Host::persistent();
    let first: WindowView = host.json(&["window", "new"]);
    let id = first.id.to_string();
    let left = first.focus.focused_block_id;
    let split: WindowView = host.json(&["window", "split", &id, &left.to_string(), "right"]);
    let top = split.focus.focused_block_id;
    let split: WindowView = host.json(&["window", "split", &id, &top.to_string(), "down"]);
    let bottom = split.focus.focused_block_id;
    let focus = |host: &Host| fixture::catalog_tab(&host.socket, first.id).unwrap().focus;

    host.run(&["block", "focus", &bottom.to_string(), "--zoom"]);
    let before = host.version();
    let receipt: CatalogVersion = host.json(&["focus", "next"]);
    assert_eq!(receipt, before);
    assert_eq!(focus(&host).zoomed_block_id, Some(bottom));

    for (args, target) in [
        (&["next", "--wrap"][..], left),
        (&["right"], top),
        (&["down"], bottom),
        (&["down", "--wrap"], top),
        (&["up", "--wrap"], bottom),
        (&["up"], top),
        (&["prev"], left),
        (&["prev", "--wrap"], bottom),
        (&["left"], left),
    ] {
        let mut cmd = vec!["focus"];
        cmd.extend_from_slice(args);
        let before = host.version();
        let receipt: CatalogVersion = host.json(&cmd);
        assert_eq!(receipt.revision, before.revision + 1, "{cmd:?}");
        assert_eq!(focus(&host).focused_block_id, target, "{cmd:?}");
        assert_eq!(focus(&host).zoomed_block_id, None, "{cmd:?}");
    }
    host.run(&["block", "focus", &left.to_string(), "--zoom"]);

    host.run(&["session", "new", "Work"]);
    let named: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let second: WindowView = host.json(&["window", "new"]);
    let before = host.version();
    for args in [
        &["focus", "prev-window"][..],
        &["focus", "prev-window", "-s", "Work", "--ungrouped"],
    ] {
        let output = host.command().args(args).output().unwrap();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(host.version(), before);
    }

    let receipt: CatalogVersion = host.json(&["focus", "next-window", "--ungrouped"]);
    assert_eq!(receipt, before);
    host.run(&["focus", "next-window", "--ungrouped", "--wrap"]);
    assert!(focus(&host).is_active);
    assert_eq!(focus(&host).zoomed_block_id, Some(left));

    let output = host
        .command()
        .env("KADE_BLOCK", left.to_string())
        .args(["focus", "next-window"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!focus(&host).is_active);

    let request = json!({"op":"session.focus_previous_window","id":null});
    let before = host.version();
    let result: Value = host.json(&["api", "request", &request.to_string()]);
    assert_eq!(result["records"][0]["revision"], before.revision + 1);
    assert!(focus(&host).is_active);

    let host = host.restart();
    assert!(focus(&host).is_active);
    assert_eq!(focus(&host).zoomed_block_id, Some(left));
    assert!(
        !fixture::catalog_tab(&host.socket, second.id)
            .unwrap()
            .focus
            .is_active
    );
    assert_eq!(fixture::catalog_tab(&host.socket, named.id), Some(named));
}

#[test]
fn each_in_flight_step_uses_the_latest_selection() {
    let host = Host::new();
    let launch: SessionCreateReceipt = host.json(&[
        "session", "new", "Work", "--window", "{}", "--window", "{}", "--window", "{}",
    ]);
    let step = ApiRequest::Session(SessionRequest::FocusNextWindow {
        scope: SessionScope::Named(launch.id),
        wrap: true,
    });
    let before = host.version();
    let pending = [
        fixture::send(&host.socket, &step),
        fixture::send(&host.socket, &step),
    ];
    let mut replies = pending.map(|stream| {
        let versions = fixture::read_records::<CatalogVersion>(stream).unwrap();
        let [version] = versions.as_slice() else {
            panic!("expected a single version")
        };
        assert_eq!(version.epoch, before.epoch);
        version.revision
    });
    replies.sort_unstable();
    assert_eq!(replies, [before.revision + 1, before.revision + 2]);
    let selected: WindowView = host.json(&["window", "inspect", "-s", "Work", "--json"]);
    assert_eq!(selected.id, launch.initial_windows[1].window);
}

#[test]
fn pane_steps_follow_layer_and_split_order_and_skip_minimized_groups() {
    let host = Host::new();
    host.run(&["session", "new", "Work"]);
    let original: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let id = original.id.to_string();
    let anchor = original.focus.focused_block_id;
    let right: WindowView = host.json(&["window", "split", &id, &anchor.to_string(), "right"]);
    let last = right.focus.focused_block_id;
    let top: WindowView = host.json(&["window", "split", &id, &last.to_string(), "up"]);
    let middle = top.focus.focused_block_id;
    let split: WindowView = host.json(&["window", "split", &id, &last.to_string(), "right"]);
    let front = split.focus.focused_block_id;
    let selected = || {
        fixture::catalog_tab(&host.socket, original.id)
            .unwrap()
            .focus
    };
    host.run(&["block", "focus", &anchor.to_string()]);
    host.run(&["focus", "next"]);
    assert_eq!(selected().focused_block_id, middle);

    let layer = |edit| {
        host.edit(&ApiRequest::Window(WindowRequest::Layer {
            id: original.id,
            edit,
        }));
    };
    let float = |pane, x| {
        layer(FloatingEdit::Float {
            pane,
            bounds: FloatingBounds {
                x,
                y: 20,
                width: 240,
                height: 180,
            },
        });
    };
    let middle_process = host.process(&host.name(middle));
    let last_process = host.process(&host.name(last));
    let front_process = host.process(&host.name(front));
    float(middle_process, 20);
    float(last_process, 400);
    float(front_process, 400);
    host.run(&["focus", "right"]);
    assert_eq!(selected().focused_block_id, front);

    let split: WindowView = host.json(&["window", "split", &id, &front.to_string(), "left"]);
    let front_child = split.focus.focused_block_id;
    layer(FloatingEdit::Raise {
        pane: middle_process,
    });
    host.run(&["block", "focus", &anchor.to_string()]);
    for (step, expected) in [
        ("next", last),
        ("next", front_child),
        ("next", front),
        ("next", middle),
        ("prev", front),
        ("prev", front_child),
        ("prev", last),
        ("prev", anchor),
    ] {
        host.run(&["focus", step]);
        assert_eq!(selected().focused_block_id, expected, "{step}");
    }

    layer(FloatingEdit::Minimize {
        pane: front_process,
    });
    host.run(&["block", "focus", &last.to_string()]);
    host.run(&["focus", "next"]);
    assert_eq!(selected().focused_block_id, middle);

    host.run(&["block", "focus", &middle.to_string()]);
    host.run(&["focus", "right"]);
    assert_eq!(selected().focused_block_id, last);

    layer(FloatingEdit::Minimize {
        pane: middle_process,
    });
    let before = host.version();
    host.run(&["focus", "left"]);
    assert_eq!(host.version(), before);
    host.run(&["focus", "prev"]);
    assert_eq!(selected().focused_block_id, anchor);

    layer(FloatingEdit::MinimizeAll);
    host.run(&["block", "focus", &anchor.to_string(), "--zoom"]);
    let before = host.version();
    for step in ["next", "prev", "right", "up", "next-window", "prev-window"] {
        let receipt: CatalogVersion = host.json(&["focus", step, "--wrap"]);
        assert_eq!(receipt, before, "{step}");
        assert_eq!(selected().zoomed_block_id, Some(anchor), "{step}");
    }
}
