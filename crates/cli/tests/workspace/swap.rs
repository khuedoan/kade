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

#[test]
fn cross_window_swap_saves_both_split_layouts_and_replays_the_exact_request() {
    let host = Host::persistent();
    host.run(&["session", "new", "work"]);
    let left: WindowView = host.json(&["window", "new", "--session", "work"]);
    let right: WindowView = host.json(&["window", "new", "--session", "work"]);
    let a = left.focus.focused_block_id;
    let b = right.focus.focused_block_id;
    let first = placed(&host, &left, a);
    let left_split = host.tab(&fixture::split(
        left.id,
        "left-split",
        first.process,
        SplitAxis::Horizontal,
    ));
    let second = placed(&host, &right, b);
    let right_split = host.tab(&fixture::split(
        right.id,
        "right-split",
        second.process,
        SplitAxis::Vertical,
    ));
    for (window, percent) in [(&left_split, "69"), (&right_split, "32")] {
        host.run(&[
            "window",
            "resize-divider",
            &window.id.to_string(),
            &window.layout.blocks[0].to_string(),
            &window.layout.blocks[1].to_string(),
            percent,
        ]);
    }
    float(&host, second);
    host.run(&["block", "focus", &right_split.layout.blocks[1].to_string()]);
    host.run(&["block", "focus", &left_split.layout.blocks[1].to_string()]);
    let mut updates = fixture::observe(&host.socket);
    let (before, windows) = updates();
    let key = request_id();
    let command = swap(before.version, key, first, second);

    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_swap BEFORE UPDATE OF snapshot ON workspaces
         BEGIN SELECT RAISE(ABORT, 'failed swap save'); END;",
    )
    .unwrap();
    assert!(
        commit(&host, &command)
            .unwrap_err()
            .contains("failed swap save")
    );
    let (unchanged, actual) = fixture::observe(&host.socket)();
    assert_eq!(unchanged.version, before.version);
    assert_eq!(actual, windows);
    db.execute_batch("DROP TRIGGER reject_swap").unwrap();

    drop(fixture::send(&host.socket, &command));
    let (after, exchanged) = updates();
    let version = commit(&host, &command).unwrap();
    let mut expected = windows;
    expected[0].layout.blocks[0] = b;
    expected[1].layout.blocks[0] = a;
    assert_eq!(exchanged, expected);
    assert_eq!(after.version, version);
    assert_eq!(version.revision, before.version.revision + 1);
    let conflict = commit(&host, &swap(before.version, key, second, first)).unwrap_err();
    assert!(conflict.contains("Request ID was used with different arguments"));
    assert!(
        commit(&host, &swap(before.version, request_id(), first, second))
            .unwrap_err()
            .contains("Pane is no longer in this tab")
    );
    assert_eq!(host.version(), version);

    drop(updates);
    drop(db);
    let host = host.restart();
    assert_eq!(fixture::observe(&host.socket)().1, exchanged);
}

#[test]
fn same_window_swap_preserves_zoom_until_the_block_changes_layer_type() {
    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new"]);
    let a = tab.focus.focused_block_id;
    let first = placed(&host, &tab, a);
    let split = host.tab(&fixture::split(
        tab.id,
        "other",
        first.process,
        SplitAxis::Horizontal,
    ));
    let b = split.layout.blocks[1];
    let second = placed(&host, &split, b);
    host.run(&["block", "focus", &a.to_string(), "--zoom"]);
    let mut updates = fixture::observe(&host.socket);
    let (before, windows) = updates();
    let mut expected = windows[0].clone();

    host.run(&["block", "swap", &a.to_string(), &b.to_string()]);
    let (after, swapped) = updates();
    expected.layout.blocks.swap(0, 1);
    assert_eq!(swapped, [expected]);
    assert_eq!(after.version.revision, before.version.revision + 1);

    float(&host, second);
    let (floated, windows) = updates();
    let command = swap(floated.version, request_id(), first, second);
    let mut expected = windows[0].clone();
    expected.layout.blocks.swap(0, 1);
    expected.focus.zoomed_block_id = None;
    assert_eq!(expected.focus.focused_block_id, a);
    let committed = commit(&host, &command).unwrap();
    let (after, swapped) = updates();
    assert_eq!(swapped, [expected]);
    assert_eq!(committed, after.version);

    minimize(&host, first);
    let (before, minimized) = updates();
    let command = swap(before.version, request_id(), first, second);
    let committed = commit(&host, &command).unwrap();
    let (after, revealed) = updates();
    let mut expected = minimized[0].clone();
    assert_eq!(expected.focus.focused_block_id, b);
    expected.layout.blocks.swap(0, 1);
    expected.layout.floating[0].minimized = false;
    assert_eq!(revealed, [expected]);
    assert_eq!(committed, after.version);
}

#[test]
fn cross_window_swap_reveals_the_group_that_receives_active_focus() {
    let host = Host::new();
    let left: WindowView = host.json(&["window", "new"]);
    let right: WindowView = host.json(&["window", "new"]);
    let first = placed(&host, &left, left.focus.focused_block_id);
    let split = host.tab(&fixture::split(
        right.id,
        "floating",
        placed(&host, &right, right.focus.focused_block_id).process,
        SplitAxis::Horizontal,
    ));
    let second = placed(&host, &split, split.layout.blocks[1]);
    float(&host, second);
    minimize(&host, second);
    host.run(&["block", "focus", &first.process.block.to_string()]);
    let mut updates = fixture::observe(&host.socket);
    let (before, mut expected) = updates();

    let receipt = commit(&host, &swap(before.version, request_id(), first, second)).unwrap();
    let (after, windows) = updates();
    assert_eq!(after.version, receipt);
    assert_eq!(after.version.revision, before.version.revision + 1);
    expected[0].layout.blocks[0] = second.process.block;
    expected[0].focus.focused_block_id = second.process.block;
    expected[0].focus.is_active = false;
    expected[1].layout.blocks[1] = first.process.block;
    expected[1].layout.floating[0].minimized = false;
    expected[1].focus.focused_block_id = first.process.block;
    expected[1].focus.is_active = true;
    assert_eq!(windows, expected);
}

#[test]
fn swap_rejects_wrong_process_placement_session_and_held_pane() {
    let host = Host::new();
    let left: WindowView = host.json(&["window", "new"]);
    let right: WindowView = host.json(&["window", "new"]);
    host.run(&["session", "new", "other"]);
    let other: WindowView = host.json(&["window", "new", "--session", "other"]);
    let first = placed(&host, &left, left.focus.focused_block_id);
    let second = placed(&host, &right, right.focus.focused_block_id);
    let foreign = placed(&host, &other, other.focus.focused_block_id);
    let split = host.tab(&fixture::split(
        left.id,
        "held",
        first.process,
        SplitAxis::Horizontal,
    ));
    let held = placed(&host, &split, split.layout.blocks[1]);
    let close = ApiRequest::Window(WindowRequest::CloseBlocks {
        client: None,
        source: left.id,
        terminals: vec![held.process],
        close: close_id(),
        at: host.version(),
    });
    host.edit(&close);
    let detached: TerminalBinding = host.json(&["block", "new"]);
    let (before, windows) = fixture::observe(&host.socket)();

    for target in [
        first,
        foreign,
        held,
        PlacedPane {
            window: left.id,
            ..second
        },
        PlacedPane {
            process: detached.process,
            ..second
        },
        PlacedPane {
            process: ProcessRef {
                process: foreign.process.process,
                ..second.process
            },
            ..second
        },
    ] {
        let command = swap(before.version, request_id(), first, target);
        commit(&host, &command).unwrap_err();
    }
    let (unchanged, actual) = fixture::observe(&host.socket)();
    assert_eq!(unchanged.version, before.version);
    assert_eq!(actual, windows);

    let command = swap(before.version, request_id(), first, second);
    commit(&host, &command).unwrap();
    let restored = host.undo(&["undo"]);
    assert_eq!(
        restored.layout.blocks,
        [second.process.block, held.process.block]
    );
    let actual = fixture::observe(&host.socket)().1;
    assert!(
        actual.iter().any(|window| {
            window.id == right.id && window.layout.blocks == [first.process.block]
        })
    );
}
