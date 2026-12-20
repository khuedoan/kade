use crate::fixture::{self, Host};
use kade_protocol::api::block::{PaneSplit, PaneTarget};
use kade_protocol::api::catalog::{PlacementReceipt, WorkspaceSnapshot};
use kade_protocol::api::window::{SplitAnchor, SplitDirection, WindowView};
use serde_json::Value;

#[test]
fn an_explicit_half_only_divides_the_anchor() {
    let host = Host::new();
    for (percent, outer, inner) in [
        (None, 0.333_334, 0.5),
        (Some("49"), 0.5, 0.51),
        (Some("50"), 0.5, 0.5),
        (Some("51"), 0.5, 0.49),
    ] {
        let start: WindowView = host.json(&["window", "new"]);
        let window = start.id.to_string();
        let pair: WindowView = host.json(&[
            "window",
            "split",
            &window,
            &start.layout.blocks[0].to_string(),
            "right",
        ]);
        let anchor = pair.layout.blocks[1].to_string();
        let mut command = vec!["window", "split", &window, &anchor, "right"];
        if let Some(percent) = percent {
            command.extend(["--percent", percent]);
        }
        let result: Value = host.json(&command);
        let tree = &result["layout"]["tree"];
        assert_eq!(tree["r"], outer, "{command:?}");
        assert_eq!(tree["b"]["r"], inner, "{command:?}");
    }
}

#[test]
fn a_nested_split_can_receive_a_new_and_a_moved_pane_without_resizing_its_children() {
    let host = Host::persistent();
    let tab: WindowView = host.json(&["window", "new"]);
    let id = tab.id.to_string();
    let first = tab.layout.blocks[0].to_string();
    let pair: WindowView = host.json(&["window", "split", &id, &first, "right", "--percent", "40"]);
    let second = pair.layout.blocks[1].to_string();
    let stack: WindowView =
        host.json(&["window", "split", &id, &second, "down", "--percent", "30"]);
    let third = stack.layout.blocks[2].to_string();
    let original = serde_json::to_value(&stack.layout.tree).unwrap();
    let side: WindowView = host.json(&[
        "window",
        "split",
        &id,
        &third,
        "left",
        "--group-with",
        &second,
        "--percent",
        "25",
    ]);
    let tree = serde_json::to_value(&side.layout.tree).unwrap();
    assert_eq!(tree["r"], original["r"]);
    assert_eq!(tree["b"]["r"], 0.25);
    assert_eq!(tree["b"]["a"]["i"], 3);
    assert_eq!(tree["b"]["b"], original["b"]);

    let other: WindowView = host.json(&["window", "new"]);
    let moving = other.layout.blocks[0].to_string();
    let from = other.id.to_string();
    let command = [
        "block",
        "move",
        &moving,
        &from,
        &id,
        "right",
        "--anchor",
        &second,
        "--group-with",
        &third,
        "--percent",
        "50",
        "--request-id",
        "10000000000000000000000000000001",
    ];
    let moved: PlacementReceipt = host.json(&command);
    let result = serde_json::to_value(&moved.destination.layout.tree).unwrap();
    assert_eq!(result["r"], tree["r"]);
    assert_eq!(result["b"]["r"], tree["b"]["r"]);
    assert_eq!(result["b"]["b"]["a"], original["b"]);
    assert_eq!(result["b"]["b"]["b"]["i"], 4);
    assert_eq!(result["b"]["b"]["r"], 0.5);
    assert_eq!(
        host.json::<Value>(&command),
        serde_json::to_value(&moved).unwrap()
    );

    let restored = host.restart();
    assert_eq!(
        fixture::catalog_tab(&restored.socket, tab.id)
            .unwrap()
            .layout,
        moved.destination.layout
    );
}

#[test]
fn an_invalid_group_cannot_publish_a_new_terminal() {
    let host = Host::new();
    let left: WindowView = host.json(&["window", "new"]);
    let right: WindowView = host.json(&["window", "new"]);
    let snapshot: WorkspaceSnapshot = host.json(&["api", "catalog"]);
    let process = |tab: &WindowView| host.process(&host.name(tab.layout.blocks[0]));
    let first = process(&left);
    for second in [first, process(&right), fixture::stale_process()] {
        host.reject(&fixture::launch(PaneTarget::Split(PaneSplit {
            id: left.id,
            pane: "wrong-group".to_owned(),
            anchor: SplitAnchor::Group { first, second },
            direction: SplitDirection::Down,
            percent: None,
            bounds: None,
        })));
        let current: WorkspaceSnapshot = host.json(&["api", "catalog"]);
        assert_eq!(current.catalog.version, snapshot.catalog.version);
        assert_eq!(current.windows, snapshot.windows);
        assert_eq!(
            current.catalog.terminals.len(),
            snapshot.catalog.terminals.len()
        );
    }
}
