use crate::fixture::{self, Host};
use crate::tabs::pid;
use kade_client::api::{close_id, request_id};
use kade_protocol::api::block::{PlacedPane, TerminalBinding};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::request::{ApiRequest, BlockRequest, WindowRequest};
use kade_protocol::api::window::{FloatingBounds, FloatingEdit, SplitAxis, WindowView};
use kade_protocol::{BlockId, ProcessRef, RequestId};
use rusqlite::Connection;

fn placed(host: &Host, window: &WindowView, block: BlockId) -> PlacedPane {
    PlacedPane {
        window: window.id,
        process: host.process(&host.name(block)),
    }
}

fn swap(
    at: CatalogVersion,
    request_id: RequestId,
    first: PlacedPane,
    second: PlacedPane,
) -> ApiRequest {
    ApiRequest::Block(BlockRequest::Swap {
        request_id,
        at,
        first,
        second,
    })
}

fn commit(host: &Host, command: &ApiRequest) -> Result<CatalogVersion, String> {
    let [version] = fixture::read_records(fixture::send(&host.socket, command))?
        .try_into()
        .expect("one swap version");
    Ok(version)
}

fn float(host: &Host, pane: PlacedPane) {
    host.edit(&ApiRequest::Window(WindowRequest::Layer {
        id: pane.window,
        edit: FloatingEdit::Float {
            pane: pane.process,
            bounds: FloatingBounds {
                x: 20,
                y: 30,
                width: 640,
                height: 480,
            },
        },
    }));
}

fn minimize(host: &Host, pane: PlacedPane) {
    host.edit(&ApiRequest::Window(WindowRequest::Layer {
        id: pane.window,
        edit: FloatingEdit::Minimize { pane: pane.process },
    }));
}

#[test]
fn swap_replays_the_original_receipt_and_accepts_a_new_request_after_a_swap_back() {
    let host = Host::new();
    let left: WindowView = host.json(&["window", "new"]);
    let right: WindowView = host.json(&["window", "new"]);
    let a = placed(&host, &left, left.focus.focused_block_id);
    let b = placed(&host, &right, right.focus.focused_block_id);
    let at = host.version();
    let command = swap(at, request_id(), a, b);

    let other: WindowView = host.json(&["window", "new"]);
    let pane = placed(&host, &other, other.focus.focused_block_id);
    let split = host.tab(&fixture::split(
        other.id,
        "third",
        pane.process,
        SplitAxis::Vertical,
    ));
    host.run(&[
        "window",
        "resize-divider",
        &other.id.to_string(),
        &split.layout.blocks[0].to_string(),
        &split.layout.blocks[1].to_string(),
        "34",
    ]);
    host.run(&["run", "--wait", "--", "true"]);
    host.run(&["session", "new", "Elsewhere"]);
    host.run(&["window", "new", "--session", "Elsewhere"]);
    let after_job = host.version();
    assert!(after_job.observes(&at));
    assert_ne!(at, after_job);
    let committed = commit(&host, &command).unwrap();
    assert_eq!(committed.revision, after_job.revision + 1);

    let back = swap(
        committed,
        request_id(),
        PlacedPane {
            window: right.id,
            ..a
        },
        PlacedPane {
            window: left.id,
            ..b
        },
    );
    let replaced = commit(&host, &back).unwrap();
    assert_eq!(commit(&host, &command).unwrap(), committed);
    let fresh = swap(at, request_id(), a, b);
    let swapped_again = commit(&host, &fresh).unwrap();
    assert_eq!(swapped_again.revision, replaced.revision + 1);
    let current = fixture::catalog_tab(&host.socket, left.id).unwrap();
    assert_eq!(current.layout.blocks, [b.process.block]);
}

#[test]
fn swap_uses_the_current_positions_after_splitting_a_selected_pane() {
    for across_windows in [false, true] {
        let host = Host::new();
        let window: WindowView = host.json(&["window", "new"]);
        let a = placed(&host, &window, window.layout.blocks[0]);
        let split = host.tab(&fixture::split(
            window.id,
            "right",
            a.process,
            SplitAxis::Horizontal,
        ));
        let b = placed(&host, &window, split.layout.blocks[1]);
        let other = if across_windows {
            host.json(&["window", "new"])
        } else {
            host.tab(&fixture::split(
                window.id,
                "bottom",
                b.process,
                SplitAxis::Vertical,
            ))
        };
        let c = placed(&host, &other, *other.layout.blocks.last().unwrap());
        let at = host.version();
        let command = swap(at, request_id(), b, c);

        host.run(&["window", "rename", &window.id.to_string(), "Renamed"]);
        host.run(&["block", "focus", &a.process.block.to_string()]);
        host.run(&[
            "window",
            "resize-divider",
            &window.id.to_string(),
            &a.process.block.to_string(),
            &b.process.block.to_string(),
            "35",
        ]);
        host.tab(&fixture::split(
            window.id,
            "adjacent",
            b.process,
            SplitAxis::Vertical,
        ));
        let (before, mut expected) = fixture::observe(&host.socket)();
        for window in &mut expected {
            for block in &mut window.layout.blocks {
                if *block == b.process.block {
                    *block = c.process.block;
                } else if *block == c.process.block {
                    *block = b.process.block;
                }
            }
        }

        let committed = commit(&host, &command).unwrap();
        let (after, actual) = fixture::observe(&host.socket)();
        assert_eq!(committed.revision, before.version.revision + 1);
        assert_eq!(after.terminals, before.terminals);
        assert!(
            actual
                .iter()
                .map(|window| (&window.id, &window.layout))
                .eq(expected.iter().map(|window| (&window.id, &window.layout)))
        );
        assert_eq!(commit(&host, &command).unwrap(), committed);
        assert_eq!(host.version(), committed);
    }
}

#[test]
fn swap_preserves_the_current_layer_after_a_floating_group_is_recreated() {
    let host = Host::new();
    let first: WindowView = host.json(&["window", "new"]);
    let a = placed(&host, &first, first.layout.blocks[0]);
    let split = host.tab(&fixture::split(
        first.id,
        "floating",
        a.process,
        SplitAxis::Horizontal,
    ));
    let b = placed(&host, &first, split.layout.blocks[1]);
    let second: WindowView = host.json(&["window", "new"]);
    let c = placed(&host, &second, second.layout.blocks[0]);
    float(&host, b);
    let command = swap(host.version(), request_id(), b, c);

    let bounds = FloatingBounds {
        x: 30,
        y: 40,
        width: 800,
        height: 600,
    };
    host.edit(&ApiRequest::Window(WindowRequest::Layer {
        id: first.id,
        edit: FloatingEdit::Bounds {
            pane: b.process,
            bounds,
        },
    }));
    minimize(&host, b);
    let committed = commit(&host, &command).unwrap();
    let layout = fixture::catalog_tab(&host.socket, first.id).unwrap().layout;
    assert_eq!(layout.blocks, [a.process.block, c.process.block]);
    assert_eq!(layout.floating[0].bounds, bounds);

    let floating = PlacedPane {
        window: first.id,
        ..c
    };
    let docked = PlacedPane {
        window: second.id,
        ..b
    };
    let next = swap(committed, request_id(), floating, docked);
    host.edit(&ApiRequest::Window(WindowRequest::Layer {
        id: first.id,
        edit: FloatingEdit::Dock { pane: c.process },
    }));
    float(&host, floating);
    let recreated = host.version();
    let swapped_back = commit(&host, &next).unwrap();
    assert_eq!(swapped_back.revision, recreated.revision + 1);
    let current = fixture::catalog_tab(&host.socket, first.id).unwrap();
    assert_eq!(current.layout.blocks, [a.process.block, b.process.block]);
    assert_eq!(current.layout.floating.len(), 1);
    assert_eq!(commit(&host, &command).unwrap(), committed);
    assert_eq!(host.version(), swapped_back);
}

#[test]
fn cross_window_cli_swap_keeps_single_pane_windows_and_processes() {
    let host = Host::new();
    let left: WindowView = host.json(&["window", "new"]);
    let right: WindowView = host.json(&["window", "new"]);
    host.run(&["window", "rename", &left.id.to_string(), "Editor"]);
    host.run(&["window", "rename", &right.id.to_string(), "Logs"]);
    let a = left.focus.focused_block_id;
    let b = right.focus.focused_block_id;
    let name_a = host.name(a);
    let name_b = host.name(b);
    let original = [host.process(&name_a), host.process(&name_b)];
    let pids = [pid(&host.socket, &name_a), pid(&host.socket, &name_b)];
    host.run(&["block", "focus", &name_a, "--zoom"]);

    let mut updates = fixture::observe(&host.socket);
    let (before, windows) = updates();
    assert_eq!(host.run(&["block", "swap", &name_a, &name_b]), "");
    let (after, exchanged) = updates();
    let mut expected = windows.clone();
    expected[0].layout.blocks[0] = b;
    expected[0].focus.focused_block_id = b;
    expected[0].focus.zoomed_block_id = None;
    expected[0].focus.is_active = false;
    expected[1].layout.blocks[0] = a;
    expected[1].focus.focused_block_id = a;
    expected[1].focus.is_active = true;
    assert_eq!(exchanged, expected);
    assert_eq!(after.version.revision, before.version.revision + 1);
    assert_eq!([host.process(&name_a), host.process(&name_b)], original);
    assert_eq!(
        pids,
        [pid(&host.socket, &name_a), pid(&host.socket, &name_b)]
    );

    assert_eq!(
        host.run(&["block", "swap", &right.id.to_string(), &name_a, &name_b]),
        ""
    );
    expected[0] = windows[0].clone();
    expected[0].focus.zoomed_block_id = None;
    expected[1] = windows[1].clone();
    assert_eq!(updates().1, expected);
}
