//! Membership on the wire is ordered by the host. Local IDs never change on a catalog update.

use super::{Builtin, Event, REFRESH, TAB, Workspace, apply, managed_pair, snapshot};
use crate::components::navigation::PaneBounds;
use crate::session::scene_process;
use gpui::TestAppContext;
use kade_protocol::api::window::{
    FloatingBounds, FloatingPane, SplitRatio, SplitTree, WindowFocus, WindowView,
};

#[gpui::test]
fn the_same_panes_in_another_wire_order_keep_zoom_focus_and_exact_dividers(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    let mut tab = managed_pair(&mut desk, "anchor_only");
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            let layout = app.workspace.layout();
            let divider = layout.layers(PaneBounds::new(1520, 800), None, None)[0].dividers[0];
            assert_eq!(
                app.workspace
                    .resize_local_divider(divider, 765)
                    .map(SplitRatio::percent),
                Some(50)
            );
            tab = app.workspace.shared_layout(0);
        });
    });

    desk.act(Builtin::ZoomOrRestorePane);
    let focused = desk.state().focus;
    assert!(desk.state().zoomed);
    tab.blocks.reverse();
    tab.tree.swap_panes(0, 1);
    let mut update = snapshot(tab, 2, "anchor_only");
    let window = &mut update.windows[0];
    window.focus.focused_block_id = window.layout.blocks[0];
    window.focus.zoomed_block_id = Some(window.layout.blocks[0]);
    apply(&mut desk, Event::Catalog(update));
    desk.refresh(REFRESH);
    assert!(
        desk.state().zoomed,
        "the catalog restored the whole workspace"
    );
    assert_eq!(desk.state().focus, focused);

    desk.act(Builtin::ZoomOrRestorePane);
    desk.cx.update(|_, cx| {
        let layout = desk.driver.desktop.read(cx).workspace.layout();
        assert_eq!(
            layout.display_tiles(1520, 800)[0].width,
            765,
            "rounded a local divider"
        );
    });
}

#[gpui::test]
fn detaching_a_live_block_removes_its_view_but_keeps_the_terminal(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let tab = managed_pair(&mut desk, "anchor_only");
    let mut detached = snapshot(tab.clone(), 2, "anchor_only");
    let placed = &mut detached.windows[0].layout;
    let block = placed.blocks.pop().expect("split");
    let released = detached.catalog.terminal(block).unwrap().name.clone();
    placed.tree = SplitTree::Pane { pane: 0 };
    detached.windows[0].focus.focused_block_id = detached.windows[0].layout.blocks[0];
    apply(&mut desk, Event::Catalog(detached));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.layout().pane_ids().len(), 1);
        assert!(app.workspace.attached_pane(&released).is_none());
        assert!(app.workspace.catalog().pane(&released).is_some());
    });

    apply(
        &mut desk,
        Event::Catalog(snapshot(tab.clone(), 3, "anchor_only")),
    );
    assert_eq!(desk.state().panes.len(), 2);

    let mut empty = snapshot(tab, 4, "anchor_only");
    empty.windows.clear();
    apply(&mut desk, Event::Catalog(empty));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.workspace.layout().is_empty());
        assert!(app.workspace.panes().is_empty());
        assert!(app.workspace.layout().is_empty());
        assert!(app.workspace.catalog().pane(&released).is_some());
    });
}

#[gpui::test]
fn an_invalid_layout_cannot_rebind_or_attach_a_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let tab = managed_pair(&mut desk, "auto_balance");
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            let ids = app.workspace.layout().ordered_panes();
            let mut entry = WindowView {
                focus: WindowFocus::new("1".repeat(32).parse().unwrap()),
                id: TAB,
                layout: tab.map_blocks(|name| scene_process(&name).block),
                session: None,
            };

            entry.layout.tree = SplitTree::Pane { pane: 99 };
            entry.layout.blocks[0] = scene_process("missing").block;
            assert!(!app.update_hosted_layout(&entry));
            assert!(app.load_shared_tab(entry.clone(), None).is_none());
            entry.layout.tree = SplitTree::Pane { pane: 0 };
            entry.layout.blocks.truncate(1);
            entry.focus = WindowFocus::new(entry.layout.blocks[0]);
            assert!(app.load_shared_tab(entry.clone(), None).is_none());
            assert!(!app.update_hosted_layout(&entry));

            entry.layout.floating.push(FloatingPane {
                pane: 99,
                splits: Vec::new(),
                bounds: FloatingBounds {
                    x: 20,
                    y: 20,
                    width: 400,
                    height: 200,
                },
                minimized: false,
            });
            assert!(app.load_shared_tab(entry, None).is_none());
            assert_eq!(app.workspace.layout().ordered_panes(), ids);
            assert_eq!(app.workspace.panes().len(), 2, "attached an unrelated pane");
        });
    });
}

#[gpui::test]
fn clearing_a_host_group_reveals_its_minimized_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pair = managed_pair(&mut desk, "auto_balance");
    let focused = desk.state().focus.expect("focused pane");
    let mut minimized = pair.clone();
    minimized.floating.push(FloatingPane {
        pane: 1,
        splits: Vec::new(),
        bounds: FloatingBounds {
            x: 25,
            y: 30,
            width: 405,
            height: 211,
        },
        minimized: true,
    });

    apply(
        &mut desk,
        Event::Catalog(snapshot(minimized, 2, "auto_balance")),
    );
    desk.refresh(REFRESH);
    let first = desk.state().focus;
    assert_ne!(first, Some(focused), "the minimized pane still owns input");
    assert_eq!(desk.state().panes.len(), 1);

    let mut update = snapshot(pair, 3, "anchor_only");
    let window = &mut update.windows[0];
    window.focus.focused_block_id = window.layout.blocks[0];
    apply(&mut desk, Event::Catalog(update));
    desk.refresh(REFRESH);
    assert_eq!(desk.state().panes.len(), 2);
    assert_eq!(desk.state().focus, first);
}

#[gpui::test]
fn an_older_catalog_does_not_remove_a_confirmed_split(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let mut tab = managed_pair(&mut desk, "auto_balance");
    let before = desk.state();
    tab.blocks.truncate(1);
    tab.tree = SplitTree::Pane { pane: 0 };
    for _ in 0..2 {
        apply(
            &mut desk,
            Event::Catalog(snapshot(tab.clone(), 0, "auto_balance")),
        );
        assert_eq!(desk.state().focus, before.focus);
        assert_eq!(desk.state().panes.len(), 2);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert_eq!(app.workspace.panes().len(), 2);
            assert_eq!(app.workspace.shared_layout(0).blocks.len(), 2);
        });
    }
}

#[gpui::test]
fn only_the_placed_block_has_a_view_or_accepts_focus(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let tab = managed_pair(&mut desk, "auto_balance");
    let mut next = snapshot(tab, 2, "auto_balance");
    let window = &mut next.windows[0];
    let block = window.layout.blocks[0];
    window.layout = window.layout.visible(|id| *id == block).unwrap();
    window.focus.focused_block_id = block;
    let detached = next.catalog.terminals[1].name.clone();
    apply(&mut desk, Event::Catalog(next));
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let before = app.workspace.focused_pane().unwrap();
            app.focus_host_pane(scene_process(&detached), cx);
            assert_eq!(app.workspace.focused_pane(), Some(before));
            assert!(app.workspace.catalog().pane(&detached).is_some());
            assert!(app.workspace.attached_pane(&detached).is_none());
            assert_eq!(app.workspace.panes().len(), 1);
        });
    });
}

#[gpui::test]
fn a_stale_ratio_on_an_equal_split_does_not_reset_zoom(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let mut tab = managed_pair(&mut desk, "auto_balance");
    tab.tree.balance();
    apply(
        &mut desk,
        Event::Catalog(snapshot(tab.clone(), 2, "auto_balance")),
    );
    desk.act(Builtin::ZoomOrRestorePane);
    assert!(desk.state().zoomed);

    let SplitTree::Split { ratio, .. } = &mut tab.tree else {
        panic!("expected a split");
    };
    *ratio = SplitRatio::from_percent(61).unwrap();
    tab.validate().expect("valid equal split");
    let mut update = snapshot(tab, 3, "auto_balance");
    let window = &mut update.windows[0];
    window.focus.zoomed_block_id = Some(window.focus.focused_block_id);
    apply(&mut desk, Event::Catalog(update));
    assert!(desk.state().zoomed, "reopening the same split cleared zoom");
}

#[gpui::test]
fn disconnect_for_another_block_keeps_the_live_terminal(cx: &mut TestAppContext) {
    use crate::session::PaneEvent;
    use kade_protocol::ProcessRef;

    let mut desk = Workspace::open(cx);
    let id = desk.state().focus.expect("focused terminal");

    desk.cx.update(|_, cx| {
        let desktop = &desk.driver.desktop;
        desktop.update(cx, |app, cx| {
            let pane = &app.workspace.panes()[&id];
            let current = pane.process.expect("live process");
            let viewer = pane.tx.as_ref().expect("attached viewer").viewer();
            let wrong_block = scene_process("unrelated");
            app.update_event(
                Event::Pane(viewer.clone(), PaneEvent::Disconnected(Some(wrong_block))),
                cx,
            );

            let pane = &app.workspace.panes()[&id];
            assert_eq!(pane.process, Some(current));
            assert!(pane.status.has_screen());

            let replacement = ProcessRef {
                process: wrong_block.process,
                ..current
            };
            app.update_event(
                Event::Pane(viewer, PaneEvent::Disconnected(Some(replacement))),
                cx,
            );
            assert_eq!(app.workspace.panes()[&id].process, Some(replacement));
        });
    });
}
