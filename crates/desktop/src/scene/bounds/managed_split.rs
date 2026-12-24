//! A split must keep its first bounds when the host publishes the same edit.

use super::{Builtin, REFRESH, Workspace, host};
use crate::connection::Host;
use crate::session::{self, Event, MAIN_WINDOW as TAB, NEXT_BOOT, TEST_BOOT as RUN, refused};
use gpui::TestAppContext;
use kade_client::session::structure::{Reply, StructureRequest};
use kade_client::{PaneBinding, PaneId};
use kade_config::commands::SplitStep;
use kade_protocol::api::catalog::{CatalogVersion, WorkspaceSnapshot};
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::{
    SplitAxis, SplitDirection, SplitPolicy, TiledLayout, WindowLayout,
};
use kade_protocol::terminal::KeyAction;
use serde_json::json;

fn snapshot(tab: WindowLayout<String>, revision: u64, policy: &str) -> WorkspaceSnapshot {
    let panes: Vec<_> = tab.blocks.iter().map(|id| json!({"name": id})).collect();
    let mut catalog = session::catalog(RUN, revision, &json!(panes));
    catalog["split_policy"] = json!(policy);

    let entry = session::scene_window(TAB, tab);
    entry.validate().expect("valid tab");
    WorkspaceSnapshot {
        catalog: serde_json::from_value(catalog).expect("valid catalog"),
        windows: vec![{
            let mut entry = entry;
            entry.focus.focused_block_id = *entry.layout.blocks.last().expect("nonempty window");
            entry.focus = entry
                .focus
                .reconciled(&entry.layout.blocks, &entry.layout.floating, &[])
                .expect("a pane remains visible");
            entry
        }],
    }
}

fn managed_pair(desk: &mut Workspace, policy: &str) -> WindowLayout<String> {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let tab = WindowLayout {
                name: "Main".into(),
                automatic_name: true,
                blocks: vec!["main".into()],
                tree: TiledLayout::Pane { pane: 0 },
                floating: Vec::new(),
            };
            app.update_event(Event::CatalogUnavailable, cx);
            app.update_event(Event::Catalog(snapshot(tab, 0, policy)), cx);
        });
    });
    desk.act(Builtin::Split(SplitDirection::Right));
    let launched = desk.state().focus.expect("newly split pane");
    desk.cx.update(|_, cx| {
        desk.driver
            .apply(launched, super::HostEvent::Ready, cx)
            .expect("deliver the initial screen");
    });
    desk.refresh(REFRESH);
    assert_eq!(desk.state().panes.len(), 2, "missing initial pair");
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let tab = app.workspace.shared_layout(0);
            let next = snapshot(tab.clone(), 1, policy);
            let request = app
                .workspace
                .catalog()
                .write_in_flight(TAB)
                .expect("pending split")
                .clone();
            let id = app.workspace.layout().focused().expect("pending pane");
            app.update_event(
                Event::Structure(Reply::Registered {
                    terminal: PaneBinding {
                        pane: id,
                        process: session::scene_process(&app.workspace.panes()[&id].resource),
                    },
                    request,
                    entry: next.windows[0].clone(),
                    version: next.catalog.version,
                }),
                cx,
            );
            app.update_event(Event::Catalog(next), cx);
            tab
        })
    })
}

#[gpui::test]
fn a_new_tab_inherits_the_active_host_session_without_a_filter(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let tab = managed_pair(&mut desk, "anchor_only");
    let mut update = snapshot(tab, 2, "anchor_only");
    let id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        .parse()
        .expect("valid session ID");
    update.catalog.sessions = vec![SessionView {
        id,
        name: "Build".into(),
    }];
    update.windows[0].session = Some(id);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::Catalog(update), cx);
            assert!(app.workspace.preferences().session_scope.is_none());
            app.new_tab(None, cx);
            assert_eq!(app.workspace.tabs().len(), 2);
            assert_eq!(app.workspace.current_session(), Some(id));
            assert!(app.workspace.preferences().session_scope.is_none());
        });
    });
}

#[gpui::test(iterations = 3)]
fn a_managed_split_keeps_its_bounds_across_host_confirmation(cx: &mut TestAppContext) {
    for (policy, expected) in [
        ("anchor_only", SplitPolicy::AnchorOnly),
        ("auto_balance", SplitPolicy::AutoBalance),
    ] {
        for order in [First::Receipt, First::Catalog] {
            check_split(cx, policy, expected, order);
        }
    }
}

#[derive(Clone, Copy)]
enum First {
    Receipt,
    Catalog,
}

fn check_split(cx: &mut TestAppContext, policy: &str, expected: SplitPolicy, order: First) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let mut tab = managed_pair(&mut desk, policy);

    desk.act(Builtin::Split(SplitDirection::Right));
    let initial = desk.state();
    let focused = initial.focus.expect("new pane");
    let request = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let id = initial.focus.expect("focused split");
        let selected = initial
            .panes
            .iter()
            .find(|p| p.id == id)
            .expect("focused split");
        assert_eq!(
            desk.driver.take_launch_size(id, cx),
            Some(selected.grid),
            "worker received the wrong split size"
        );
        tab.blocks
            .push(app.workspace.panes()[&focused].resource.clone());
        app.workspace
            .catalog()
            .write_in_flight(TAB)
            .expect("an active request")
            .clone()
    });
    let layout = &mut tab.tree;
    assert!(
        layout.insert_split(1, 2, SplitAxis::Horizontal.into(), expected),
        "missing anchor"
    );

    let version = CatalogVersion {
        epoch: RUN,
        revision: 2,
    };
    let snapshot = snapshot(tab, 2, policy);
    let entry = snapshot.windows[0].clone();
    let process = snapshot
        .catalog
        .terminal(entry.layout.blocks[2])
        .expect("split terminal in catalog")
        .process(RUN);
    let reply = Event::Structure(Reply::Registered {
        terminal: PaneBinding {
            pane: focused,
            process,
        },
        request,
        entry,
        version,
    });
    let update = Event::Catalog(snapshot);
    let events = match order {
        First::Receipt => [reply, update],
        First::Catalog => [update, reply],
    };

    for event in events {
        apply(&mut desk, event);
        for tick in 1..=6 {
            desk.refresh(REFRESH);
            let next = desk.state();
            assert_eq!(next.focus, initial.focus, "confirmation changed focus");
            assert_eq!(next.panes.len(), 3, "confirmation lost a pane");
            for (pane, before) in next.panes.iter().zip(&initial.panes) {
                assert_eq!(pane.id, before.id, "confirmation reordered panes");
                assert_eq!(pane.tile, before.tile, "{policy} tick {tick}");
            }
        }
    }
}

fn failed_launch(desk: &mut Workspace, id: PaneId, attempt: Option<StructureRequest>) -> Event {
    let viewer = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        app.workspace.panes()[&id]
            .tx
            .as_ref()
            .expect("provisional viewer")
            .viewer()
    });
    Event::Pane(viewer, session::PaneEvent::LaunchFailed(attempt))
}

fn apply(desk: &mut Workspace, event: Event) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(event, cx);
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
}

#[gpui::test(iterations = 3)]
fn rejecting_an_earlier_resize_keeps_the_last_divider_target(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "auto_balance";
    let before = managed_pair(&mut desk, policy);
    desk.refresh(REFRESH);
    let left = desk.state().panes[0].tile;

    desk.act(Builtin::Resize(SplitStep::Grow));
    let first = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        app.workspace
            .catalog()
            .write_in_flight(TAB)
            .expect("an active request")
            .clone()
    });
    let intermediate = desk.state().panes[0].tile;
    assert_ne!(left, intermediate, "the first key did not resize the pane");

    desk.act(Builtin::Resize(SplitStep::Grow));
    let target = desk.state().panes[0].tile;
    assert_ne!(
        target, intermediate,
        "the second key did not resize the pane"
    );
    let updated = desk
        .cx
        .update(|_, cx| desk.driver.desktop.read(cx).workspace.shared_layout(0));

    let refusal = Event::Structure(Reply::Edited(first.clone(), Err(refused("Save failed"))));
    apply(&mut desk, refusal);
    assert_eq!(
        desk.state().panes[0].tile,
        target,
        "a refusal reset a later divider edit"
    );
    let second = desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .read(cx)
            .workspace
            .catalog()
            .write_in_flight(TAB)
            .expect("an active request")
            .clone()
    });
    assert!(
        !first.matches(&second),
        "the next edit needs a fresh request"
    );

    let version = CatalogVersion {
        epoch: RUN,
        revision: 3,
    };
    let stale = Event::Structure(Reply::Edited(first, Ok(version)));
    let accepted = Event::Structure(Reply::Edited(second, Ok(version)));
    for message in [
        stale,
        accepted,
        Event::Catalog(snapshot(before, 2, policy)),
        Event::Catalog(snapshot(updated, 3, policy)),
    ] {
        apply(&mut desk, message);
        assert_eq!(
            desk.state().panes[0].tile,
            target,
            "the divider jumped after a host update"
        );
    }
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(
            !app.workspace.catalog().pending_write(TAB),
            "confirmation did not release the tab"
        );
    });
}

#[gpui::test(iterations = 3)]
fn adding_a_sibling_cannot_revert_a_pending_divider(cx: &mut TestAppContext) {
    let host = tempfile::tempdir().expect("isolated host");
    let mut desk = host::with_hosts(
        cx,
        [Host::directory(host.path()).expect("workspace directory")],
        false,
    );
    let policy = "anchor_only";
    let mut old = managed_pair(&mut desk, policy);
    desk.refresh(REFRESH);
    let original = desk.state().panes[0].tile;
    desk.act(Builtin::Resize(SplitStep::Grow));
    let target = desk.state().panes[0].tile;
    assert_ne!(target, original, "resize had no effect");
    let (request, mut updated) = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        (
            app.workspace
                .catalog()
                .write_in_flight(TAB)
                .expect("an active request")
                .clone(),
            app.workspace.shared_layout(0),
        )
    });

    for tab in [&mut old, &mut updated] {
        tab.blocks.push("additional".into());
        let tree = &mut tab.tree;
        assert!(
            tree.insert_split(1, 2, SplitAxis::Vertical.into(), SplitPolicy::AnchorOnly),
            "second column"
        );
    }

    let receipt = CatalogVersion {
        epoch: RUN,
        revision: 3,
    };
    for event in [
        Event::Catalog(snapshot(old, 2, policy)),
        Event::Catalog(snapshot(updated, 3, policy)),
        Event::Structure(Reply::Edited(request, Ok(receipt))),
    ] {
        apply(&mut desk, event);
        assert_eq!(
            desk.state().panes[0].tile,
            target,
            "host reset the committed divider"
        );
    }
    assert_eq!(desk.state().panes.len(), 3, "lost peer split");
}

#[gpui::test]
fn a_blocked_input_fence_rejects_edits_before_geometry_or_focus_changes(cx: &mut TestAppContext) {
    use kade_client::terminal::InputError;
    use std::sync::Arc;

    let host = tempfile::tempdir().expect("isolated host");
    let mut desk = host::with_hosts(
        cx,
        [Host::directory(host.path()).expect("workspace directory")],
        false,
    );
    managed_pair(&mut desk, "auto_balance");
    desk.refresh(REFRESH);
    let before = desk.state();
    let order = desk.cx.update(|_, cx| {
        Arc::clone(
            desk.driver
                .desktop
                .read(cx)
                .workspace
                .catalog()
                .input_order()
                .unwrap(),
        )
    });
    let _input = order
        .input(&Arc::new(()), |_| Err(InputError::Full))
        .expect("start input before the resize");

    for command in [
        Builtin::Resize(SplitStep::Grow),
        Builtin::Split(SplitDirection::Down),
        Builtin::NewTab,
    ] {
        desk.act(command);
        let after = desk.state();
        assert_eq!(
            after.panes.len(),
            before.panes.len(),
            "created a rejected pane"
        );
        assert_eq!(
            after.panes[0].tile, before.panes[0].tile,
            "saved a rejected edit"
        );
        assert_eq!(after.focus, before.focus, "moved focus on rejection");
    }
    desk.cx.update(|_, cx| {
        assert!(
            !desk
                .driver
                .desktop
                .read(cx)
                .workspace
                .catalog()
                .pending_write(TAB),
            "queued a rejected resize"
        );
    });
}

#[gpui::test]
fn a_full_queue_leaves_geometry_and_focus_unchanged(cx: &mut TestAppContext) {
    use crate::layout;
    use gpui::{Modifiers, point, px};
    use kade_protocol::api::window::{LayoutEdit, MAX_PANES_PER_WINDOW, SplitResize};

    let host = tempfile::tempdir().expect("isolated host");
    let mut desk = host::with_hosts(
        cx,
        [Host::directory(host.path()).expect("workspace directory")],
        false,
    );
    managed_pair(&mut desk, "auto_balance");
    desk.refresh(REFRESH);
    desk.act(Builtin::Resize(SplitStep::Grow));
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            for _ in 0..MAX_PANES_PER_WINDOW {
                assert!(
                    app.edit_layout(TAB, LayoutEdit::Split(SplitResize::Balance)),
                    "queue filled early"
                );
            }
        });
    });
    let before = desk.state();

    for command in [
        Builtin::Resize(SplitStep::Grow),
        Builtin::BalanceSplits,
        Builtin::Split(SplitDirection::Down),
    ] {
        desk.act(command);
        let now = desk.state();
        assert_eq!(now.panes.len(), before.panes.len(), "saved an unsent split");
        assert_eq!(now.focus, before.focus, "focused an unsent pane");
        for (pane, earlier) in now.panes.iter().zip(&before.panes) {
            assert_eq!(pane.id, earlier.id, "reordered a pane");
            assert_eq!(pane.tile, earlier.tile, "saved an unsent position");
        }
    }

    let center = before.sidebar_width + before.panes[0].tile.right;
    let grip = point(px(layout::logical_pixels(center)), px(220.));
    let end = point(grip.x + px(60.), grip.y);
    desk.grab(grip);
    desk.drag_to(end, Modifiers::none());
    assert_eq!(
        desk.state().panes[0].tile,
        before.panes[0].tile,
        "previewed an unsendable resize"
    );
    desk.release(end, Modifiers::none());

    desk.act(Builtin::FloatOrDockPane);
    let now = desk.state();
    assert!(!now.panes.iter().any(|pane| pane.floating));
    assert_eq!(
        now.panes[0].tile, before.panes[0].tile,
        "saved an unsent float"
    );
}

#[gpui::test(iterations = 3)]
fn a_managed_launch_uses_the_first_visible_grid(cx: &mut TestAppContext) {
    use gpui::{px, size};

    #[derive(Clone, Copy, Debug)]
    enum View {
        Tiled,
        Focused,
        PaneList,
        Compact,
    }

    for action in [
        Builtin::Split(SplitDirection::Right),
        Builtin::NewTab,
        Builtin::NewFloatingTerminal,
    ] {
        for view in [View::Tiled, View::Focused, View::PaneList, View::Compact] {
            let directory = tempfile::tempdir().expect("isolated host");
            let remote = Host::directory(directory.path()).expect("workspace directory");
            let mut desk = host::with_hosts(cx, [remote], false);
            managed_pair(&mut desk, "auto_balance");
            match view {
                View::Tiled => {}
                View::Focused => desk.act(Builtin::ToggleFocusMode),
                View::PaneList => {
                    desk.act(Builtin::ToggleFocusMode);
                    desk.act(Builtin::ToggleSidebar);
                }
                View::Compact => {
                    desk.cx.simulate_resize(size(px(650.), px(720.)));
                    desk.refresh(REFRESH);
                }
            }

            let before = desk.state().focus;
            desk.act(action);
            let state = desk.state();
            if matches!(action, Builtin::NewFloatingTerminal) && !matches!(view, View::Tiled) {
                assert_eq!(state.focus, before, "floats are disabled in {view:?}");
                continue;
            }

            assert_ne!(state.focus, before, "{action:?} in {view:?}");
            let id = state.focus.expect("selected pane");
            let sent = desk.cx.update(|_, cx| desk.driver.take_launch_size(id, cx));
            let visible = state
                .panes
                .iter()
                .find(|p| p.id == id)
                .expect("visible pane");
            assert_eq!(sent, Some(visible.grid), "{action:?} in {view:?}");
        }
    }
}

#[gpui::test(iterations = 3)]
fn a_swap_follows_the_latest_published_order(cx: &mut TestAppContext) {
    use kade_protocol::api::window::PanePlacement;

    for order in [First::Receipt, First::Catalog] {
        let directory = tempfile::tempdir().expect("isolated host");
        let remote = Host::directory(directory.path()).expect("workspace directory");
        let mut desk = host::with_hosts(cx, [remote], false);
        let mut swapped = managed_pair(&mut desk, "auto_balance");
        desk.refresh(REFRESH);
        let before = desk.state();
        let pane = before.panes[0].id;
        let target = before.panes[1].id;
        let request = desk.cx.update(|_, cx| {
            desk.driver.desktop.update(cx, |app, cx| {
                app.place_pane(pane, target, PanePlacement::Swap, cx);
                app.workspace
                    .catalog()
                    .write_in_flight(TAB)
                    .expect("an active request")
                    .clone()
            })
        });
        swapped.tree.swap_panes(0, 1);

        let revision = CatalogVersion {
            epoch: RUN,
            revision: 2,
        };
        let receipt = Event::Structure(Reply::Edited(request, Ok(revision)));
        let mut update = snapshot(swapped, 3, "auto_balance");
        let window = &mut update.windows[0];
        window.focus.focused_block_id = window.layout.blocks[0];
        let catalog = Event::Catalog(update);
        let events = match order {
            First::Receipt => [receipt, catalog],
            First::Catalog => [catalog, receipt],
        };
        for event in events {
            apply(&mut desk, event);
        }

        let after = desk.state();
        let moved = after
            .panes
            .iter()
            .find(|p| p.id == pane)
            .expect("source pane");
        assert_eq!(
            moved.tile, before.panes[1].tile,
            "missed the confirmed swap"
        );
        assert_eq!(after.focus, Some(pane), "lost the dragged pane");
    }
}
