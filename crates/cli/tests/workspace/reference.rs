//! Compare the same user actions on two fresh local servers. Bind generated
//! IDs at creation so movement, Undo and recovery cannot silently replace them.

mod rex;

use crate::fixture::{Host, observe, wait_for};
use kade_client::api::request_id;
use kade_protocol::api::catalog::{PlacementReceipt, WorkspaceSnapshot};
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::{TiledLayout, WindowBuildReceipt, WindowView};
use kade_protocol::{BlockId, SessionId, WindowId};
use rex::Rex;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, PartialEq, Eq)]
struct Window {
    id: String,
    active: bool,
    focused: String,
    blocks: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    windows: Vec<Window>,
    detached: BTreeSet<String>,
}

struct Pair {
    host: Host,
    reference: Rex,
    session: SessionId,
    windows: HashMap<WindowId, String>,
    blocks: HashMap<BlockId, String>,
}

impl Pair {
    fn new() -> Self {
        let reference = Rex::new();
        let host = Host::persistent();
        let session: SessionCreateReceipt = host.json(&["session", "new", "work"]);
        Self {
            host,
            reference,
            session: session.id,
            windows: HashMap::new(),
            blocks: HashMap::new(),
        }
    }

    fn snapshot(&self) -> Snapshot {
        let snapshot: WorkspaceSnapshot = self.host.json(&["api", "catalog"]);
        assert!(
            snapshot
                .catalog
                .sessions
                .iter()
                .any(|s| s.id == self.session)
        );
        let mut detached: BTreeSet<_> = snapshot
            .catalog
            .terminals
            .iter()
            .filter(|t| t.session == Some(self.session))
            .map(|t| self.blocks[&t.block_id].clone())
            .collect();
        let windows = snapshot
            .windows
            .iter()
            .filter(|w| w.session == Some(self.session))
            .map(|w| {
                let mut blocks = Vec::new();
                w.layout.tree.visit_panes(|i| {
                    let id = &self.blocks[&w.layout.blocks[usize::from(i)]];
                    assert!(detached.remove(id), "one live owner per block");
                    blocks.push(id.clone());
                });
                Window {
                    id: self.windows[&w.id].clone(),
                    active: w.focus.is_active,
                    focused: self.blocks[&w.focus.focused_block_id].clone(),
                    blocks,
                }
            })
            .collect();
        Snapshot { windows, detached }
    }

    #[track_caller]
    fn check(&self, stage: &str) {
        assert_eq!(self.snapshot(), self.reference.snapshot(), "{stage}");
    }

    fn open(&mut self) -> WindowView {
        let window: WindowView = self.host.json(&["window", "new", "--session", "work"]);
        let other = self.reference.shell(&["window", "new"]);
        self.windows.insert(window.id, rex::id(&other["window_id"]));
        self.blocks
            .insert(window.layout.blocks[0], rex::id(&other["block_ids"][0]));
        self.check("new window");
        window
    }

    fn split(&mut self, window: &WindowView) -> BlockId {
        let anchor = window.layout.blocks[0];
        let updated: WindowView = self.host.json(&[
            "window",
            "split",
            &window.id.to_string(),
            &anchor.to_string(),
            "right",
        ]);
        let split = self
            .reference
            .shell(&["split", "-b", &self.blocks[&anchor]]);
        let added = updated.layout.blocks[1];
        self.blocks.insert(added, rex::id(&split["block_ids"][0]));
        self.check("split and follow focus");
        added
    }

    fn detach(&self, window: &WindowView, block: BlockId) {
        self.host.run(&[
            "block",
            "detach",
            &block.to_string(),
            &window.id.to_string(),
        ]);
        self.reference.call(
            "session.detach_block",
            &json!({"block_id":self.blocks[&block]}),
        );
        self.check("detach and choose a surviving focus");
    }

    fn place(&self, block: BlockId, from: Option<&WindowView>, to: &WindowView) {
        let id = block.to_string();
        let destination = to.id.to_string();
        if let Some(source) = from {
            self.host.run(&[
                "block",
                "move",
                &id,
                &source.id.to_string(),
                &destination,
                "right",
            ]);
        } else {
            self.host
                .run(&["block", "place", &id, &destination, "right"]);
        }
        self.reference.call(
            "session.move_block",
            &json!({
                "block_id": self.blocks[&block],
                "anchor_block_id": self.blocks[&to.layout.blocks[0]],
                "direction": "horizontal",
                "side": "after"
            }),
        );
        self.check("place or transfer a block");
    }

    fn close_and_undo(&self, window: WindowId) {
        self.host.run(&["window", "close", &window.to_string()]);
        let closed = self.reference.close_and_undo(&self.windows[&window]);
        assert_eq!(
            self.snapshot().windows,
            closed,
            "fallback to the last selected window"
        );
        self.host.run(&["undo"]);
        self.check("Undo restores order, identity and focus");
    }

    fn restart(mut self) -> Self {
        self.host = self.host.restart();
        self.reference = self.reference.restart();
        self.check("recover layout and detached blocks");
        self
    }

    fn exit(&self, window: &WindowView) {
        let block = window.layout.blocks[0];
        self.host
            .run(&["send", "--submit", &block.to_string(), "exit 0"]);
        self.reference
            .run(&["send", "-s", "work", "-b", &self.blocks[&block], "exit 0\r"]);
        let absent = |state: &Snapshot| {
            !state
                .windows
                .iter()
                .any(|w| w.id == self.windows[&window.id])
        };
        wait_for("exited terminals", || {
            (absent(&self.snapshot()) && absent(&self.reference.snapshot())).then_some(())
        });
        self.check("exit the last shell in a window");
    }
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn move_from_an_inactive_window_into_the_active_window() {
    let mut pair = Pair::new();
    let source = pair.open();
    let destination = pair.open();
    pair.place(source.layout.blocks[0], Some(&source), &destination);
    pair.host.stop();
    pair.reference.stop();
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn a_detached_pane_can_move_to_the_left_of_an_anchor() {
    let mut pair = Pair::new();
    let tab = pair.open();
    let block = pair.split(&tab);
    pair.detach(&tab, block);
    let anchor = tab.layout.blocks[0];
    let receipt: PlacementReceipt = pair.host.json(&[
        "block",
        "place",
        &block.to_string(),
        &tab.id.to_string(),
        "left",
        "--anchor",
        &anchor.to_string(),
        "--percent",
        "30",
    ]);
    pair.reference.call(
        "session.move_block",
        &json!({"block_id":pair.blocks[&block],"anchor_block_id":pair.blocks[&anchor],
            "direction":"horizontal","side":"before","ratio":0.3}),
    );
    pair.check("place the detached pane");
    let view = pair.reference.view();
    let split = &view["windows"][0]["layers"][0]["layout"]["split"];
    let tree = serde_json::to_value(&receipt.destination.layout.tree).unwrap();
    assert_eq!(tree["r"], split["ratio"]);
    assert_eq!(tree["a"]["i"], 1);
    assert_eq!(split["before"]["block_id"], pair.blocks[&block]);
    pair.host.stop();
    pair.reference.stop();
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn focus_movement_undo_and_recovery() {
    let mut pair = Pair::new();
    let editor = pair.open();
    let shell = pair.open();
    let logs = pair.open();
    for window in [&editor, &logs, &shell] {
        pair.host.run(&["window", "focus", &window.id.to_string()]);
        pair.reference.call(
            "session.focus_window",
            &json!({"window_id":pair.windows[&window.id]}),
        );
        pair.check("focus history");
    }
    pair.host.run(&[
        "window",
        "move",
        &logs.id.to_string(),
        "--before",
        &editor.id.to_string(),
    ]);
    pair.reference.call(
        "session.move_window",
        &json!({"window_id":pair.windows[&logs.id],"before_window_id":pair.windows[&editor.id]}),
    );
    pair.check("move window");
    let build = pair.split(&shell);
    pair.detach(&shell, build);
    pair.place(build, None, &editor);
    pair.place(build, Some(&editor), &logs);
    pair.place(build, Some(&logs), &editor);
    pair.host
        .run(&["block", "focus", &build.to_string(), &editor.id.to_string()]);
    pair.reference.call(
        "session.focus_block",
        &json!({"block_id":pair.blocks[&build]}),
    );
    pair.check("focus a block in another window");
    pair.close_and_undo(editor.id);
    pair.detach(&editor, build);
    let mut recovered = pair.restart();
    recovered.exit(&editor);
    recovered.open();
    recovered.host.stop();
    recovered.reference.stop();
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn relative_focus_at_pane_and_window_edges() {
    let mut pair = Pair::new();
    let editor = pair.open();
    let upper = pair.split(&editor);
    let lower: WindowView = pair.host.json(&[
        "window",
        "split",
        &editor.id.to_string(),
        &upper.to_string(),
        "down",
    ]);
    let split = pair
        .reference
        .shell(&["split", "-b", &pair.blocks[&upper], "--split", "below"]);
    pair.blocks.insert(
        lower.focus.focused_block_id,
        rex::id(&split["block_ids"][0]),
    );
    pair.check("split below");
    pair.open();

    for (step, wrap) in [
        ("next-window", false),
        ("next-window", true),
        ("next", false),
        ("next", true),
        ("prev", false),
        ("prev", true),
        ("up", false),
        ("up", true),
        ("down", false),
        ("down", true),
        ("left", false),
        ("left", true),
        ("right", false),
        ("right", true),
        ("prev-window", false),
        ("prev-window", true),
        ("prev-window", false),
        ("next-window", false),
    ] {
        let mut kade = vec!["focus", "-s", "work", step];
        let mut other = step.strip_suffix("-window").map_or_else(
            || vec!["focus", "-s", "work", step],
            |step| vec!["window", "focus", "-s", "work", step],
        );
        if wrap {
            kade.push("--wrap");
            other.push("--wrap");
        }
        pair.host.run(&kade);
        pair.reference.run(&other);
        pair.check(&kade.join(" "));
    }
    pair.host.stop();
    pair.reference.stop();
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn move_a_live_block_to_each_side_of_an_anchor() {
    use kade_protocol::api::window::{SplitAxis, SplitRatio};

    let mut pair = Pair::new();
    let source = pair.open();
    let moving = pair.split(&source);
    let block = moving.to_string();
    let target = pair.open();
    let mut from = source.id.to_string();

    for (to, direction, reference, percent) in [
        (&source, "left", "left", Some("30")),
        (&source, "up", "above", Some("27")),
        (&target, "down", "below", Some("60")),
        (&target, "right", "right", Some("40")),
        (&target, "left", "left", None),
        (&source, "up", "above", Some("90")),
        (&source, "down", "below", Some("1")),
        (&source, "down", "below", Some("99")),
    ] {
        let anchor = to.layout.blocks[0];
        let id = to.id.to_string();
        let other = anchor.to_string();
        let mut kade = vec![
            "block", "move", &block, &from, &id, direction, "--anchor", &other,
        ];
        let mut rex = vec![
            "move",
            "-s",
            "work",
            &pair.blocks[&moving],
            reference,
            &pair.blocks[&anchor],
        ];
        if let Some(percent) = percent {
            kade.extend(["--percent", percent]);
            rex.extend(["--ratio", percent]);
        }
        let moved: PlacementReceipt = pair.host.json(&kade);
        pair.reference.run(&rex);
        pair.check(direction);

        let view = pair.reference.view();
        let window = view["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|window| window["window_id"] == pair.windows[&to.id])
            .unwrap();
        let split = &window["layers"][0]["layout"]["split"];
        let TiledLayout::Split { axis, ratio, .. } = moved.destination.layout.tree else {
            panic!("Expected a split for {direction}");
        };
        let axis = match axis {
            SplitAxis::Horizontal => "horizontal",
            SplitAxis::Vertical => "vertical",
        };
        assert_eq!(split["direction"], axis);
        assert_eq!(
            SplitRatio::try_from(split["ratio"].as_f64().unwrap()),
            Ok(ratio)
        );
        from = id;
    }

    pair.host.stop();
    pair.reference.stop();
}

#[track_caller]
fn compare_dividers(tree: &TiledLayout, reference: &serde_json::Value) {
    use kade_protocol::api::window::{SplitAxis, SplitRatio};

    let TiledLayout::Split {
        axis,
        ratio,
        first,
        second,
        ..
    } = tree
    else {
        assert!(reference["block_id"].is_string(), "{reference}");
        return;
    };
    let split = &reference["split"];
    assert_eq!(
        split["direction"],
        match axis {
            SplitAxis::Horizontal => "horizontal",
            SplitAxis::Vertical => "vertical",
        }
    );
    assert_eq!(
        SplitRatio::try_from(split["ratio"].as_f64().unwrap()),
        Ok(*ratio)
    );
    compare_dividers(first, &split["before"]);
    compare_dividers(second, &split["after"]);
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn explicit_percentages_keep_the_outer_divider() {
    let mut pair = Pair::new();
    for percent in ["49", "50", "51"] {
        let tab = pair.open();
        let block = pair.split(&tab);
        let result: WindowView = pair.host.json(&[
            "window",
            "split",
            &tab.id.to_string(),
            &block.to_string(),
            "right",
            "--percent",
            percent,
        ]);
        let reference =
            pair.reference
                .shell(&["split", "-b", &pair.blocks[&block], "--ratio", percent]);
        pair.blocks
            .insert(result.layout.blocks[2], rex::id(&reference["block_ids"][0]));
        pair.check(percent);
        let view = pair.reference.view();
        let latest = view["windows"].as_array().unwrap().last().unwrap();
        compare_dividers(&result.layout.tree, &latest["layers"][0]["layout"]);
    }
    pair.host.stop();
    pair.reference.stop();
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn a_new_column_beside_a_stack_preserves_its_divider() {
    let mut pair = Pair::new();
    let tab = pair.open();
    let window = tab.id.to_string();
    let first = tab.layout.blocks[0];
    let anchor = first.to_string();
    let stack: WindowView = pair.host.json(&[
        "window",
        "split",
        &window,
        &anchor,
        "down",
        "--percent",
        "70",
    ]);
    let second = stack.layout.blocks[1];
    let lower = pair.reference.shell(&[
        "split",
        "-b",
        &pair.blocks[&first],
        "--split=below",
        "--ratio",
        "70",
    ]);
    pair.blocks.insert(second, rex::id(&lower["block_ids"][0]));
    pair.check("stack");
    let view = pair.reference.view();
    let original = &view["windows"][0]["layers"][0]["layout"];
    compare_dividers(&stack.layout.tree, original);
    let updated: WindowView = pair.host.json(&[
        "window",
        "split",
        &window,
        &anchor,
        "right",
        "--group-with",
        &second.to_string(),
        "--percent",
        "30",
        "--focus=false",
    ]);
    let sibling = pair.reference.call("session.new_split", &json!({
        "anchor_id": original["split"]["split_id"],
        "direction": "horizontal",
        "side": "after",
        "ratio": 0.7,
        "layout": {"block": {"flavor": "com.superlogical.terminal.shell", "options":{"command":["/bin/sh"],"shell":"none"}}}
    }));
    pair.blocks
        .insert(updated.layout.blocks[2], rex::id(&sibling["block_ids"][0]));
    pair.check("split beside group");
    let view = pair.reference.view();
    compare_dividers(
        &updated.layout.tree,
        &view["windows"][0]["layers"][0]["layout"],
    );
    pair.host.stop();
    pair.reference.stop();
}

#[test]
#[ignore = "set KADE_REFERENCE_CLI to an installed Rex helper"]
fn a_layout_starts_beside_a_pane_or_group() {
    let mut pair = Pair::new();
    let window = pair.open();
    let first = window.layout.blocks[0];
    let second = pair.split(&window);
    let pane = json!({"pane": {}});
    let layout = json!({"split": {
        "axis": "y", "ratio": 0.6, "first": pane,
        "second": {"split": {"axis": "x", "ratio": 0.7, "first": pane, "second": pane}}
    }})
    .to_string();
    let shell = json!({"block": {"flavor": "com.superlogical.terminal.shell",
        "options": {"command": ["/bin/sh"], "shell": "none"}}});
    let reference_layout = json!({"split": {
        "direction": "vertical", "ratio": 0.6, "before": shell,
        "after": {"split": {"direction": "horizontal", "ratio": 0.7, "before": shell, "after": shell}}
    }});

    for (direction, side, ratio, group) in
        [("down", "after", 0.75, false), ("up", "before", 0.25, true)]
    {
        let before = pair.reference.view();
        let anchor = if group {
            rex::id(&before["windows"][0]["layers"][0]["layout"]["split"]["split_id"])
        } else {
            pair.blocks[&first].clone()
        };
        let old = pair.host.version();
        let id = window.id.to_string();
        let first_id = first.to_string();
        let second_id = second.to_string();
        let request_id = request_id().to_string();
        let mut args = vec![
            "window",
            "split",
            &id,
            &first_id,
            direction,
            "--percent",
            "25",
            "--layout",
            &layout,
            "--request-id",
            &request_id,
        ];
        if group {
            args.extend(["--group-with", &second_id]);
        }
        let receipt: WindowBuildReceipt = pair.host.json(&args);
        let reference_request = json!({
            "anchor_id": anchor, "direction": "vertical", "side": side,
            "ratio": ratio, "layout": reference_layout, "idempotency_key": request_id,
        });
        let reference = pair.reference.call("session.new_split", &reference_request);
        assert_eq!(
            pair.reference.call("session.new_split", &reference_request),
            reference
        );
        let blocks = reference["block_ids"].as_array().unwrap();
        assert_eq!(blocks.len(), receipt.window.terminals().count());
        for (pane, block) in receipt.window.terminals().zip(blocks) {
            pair.blocks.insert(pane.process.block, rex::id(block));
        }
        pair.check(direction);
        let (_, windows) = observe(&pair.host.socket)();
        compare_dividers(
            &windows[0].layout.tree,
            &pair.reference.view()["windows"][0]["layers"][0]["layout"],
        );
        assert_eq!(pair.host.json::<WindowBuildReceipt>(&args), receipt);
        assert_eq!(receipt.version.revision, old.revision + 1);
        assert_eq!(pair.host.version(), receipt.version);
    }
    pair.host.stop();
    pair.reference.stop();
}
