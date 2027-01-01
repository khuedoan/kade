//! A split must keep its first bounds when the host publishes the same edit.

mod geometry;
mod recovery;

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

#[gpui::test(iterations = 3)]
fn canceling_dependent_splits_preserves_the_tab_refusal(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    managed_pair(&mut desk, "auto_balance");
    let before = desk.state();

    desk.act(Builtin::NewTab);
    let first = desk.state().focus.expect("new tab");
    let request = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let tab = app.workspace.tabs().current().id;
        assert!(
            desk.driver.take_launch_size(first, cx).is_some(),
            "missing create"
        );
        app.workspace
            .catalog()
            .write_in_flight(tab)
            .expect("an active request")
            .clone()
    });

    desk.act(Builtin::Split(SplitDirection::Right));
    let second = desk.state().focus.expect("first split");
    desk.act(Builtin::Split(SplitDirection::Down));
    let third = desk.state().focus.expect("second split");
    assert_eq!(
        desk.state().panes.len(),
        3,
        "dependent panes must be visible"
    );
    desk.cx.update(|_, cx| {
        for id in [second, third] {
            assert_eq!(
                desk.driver.take_launch_size(id, cx),
                None,
                "split overtook the create"
            );
        }
    });

    let error = refused("Could not save the tab: Read-only workspace");
    apply(
        &mut desk,
        Event::Structure(Reply::Edited(request.clone(), Err(error))),
    );
    for id in [first, third, second] {
        let failed = failed_launch(&mut desk, id, None);
        apply(&mut desk, failed);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert_eq!(
                app.feedback.current_message(),
                Some("Could not save the tab: Read-only workspace")
            );
            assert!(
                !app.workspace.panes().contains_key(&id),
                "abandoned pane still open"
            );
            assert!(
                !app.workspace.catalog().pending_write(request.tab()),
                "create still pending"
            );
        });
    }

    let restored = desk.state();
    assert_eq!(restored.tab, before.tab);
    assert_eq!(restored.tabs, before.tabs);
    assert_eq!(restored.focus, before.focus);
}

#[gpui::test]
fn a_local_file_follows_a_managed_terminal_without_publishing_the_split(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    let mut tab = managed_pair(&mut desk, policy);
    let file = super::file_panes::open_file(&mut desk);
    let initial = desk.bounds("file-tile-3");
    desk.act(Builtin::Resize(SplitStep::Grow));
    assert_ne!(initial, desk.bounds("file-tile-3"));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.shared_layout(0), tab);
        assert!(
            !app.workspace.catalog().pending_write(TAB),
            "published a file resize"
        );
    });

    tab.tree.swap_panes(0, 1);
    apply(&mut desk, Event::Catalog(snapshot(tab, 2, policy)));
    let moved = desk.bounds("file-tile-3");
    assert!(moved.left() < initial.left(), "file stayed behind");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.workspace.layout().contains(file));
        assert_eq!(app.workspace.layout().focused(), Some(file));
        assert!(!app.workspace.catalog().pending_write(TAB));
    });

    desk.act(Builtin::Split(SplitDirection::Right));
    let state = desk.state();
    let id = state.focus.expect("new terminal");
    let sent = desk.cx.update(|_, cx| desk.driver.take_launch_size(id, cx));
    let tile = state
        .panes
        .iter()
        .find(|pane| pane.id == id)
        .expect("visible split");
    assert_eq!(sent, Some(tile.grid), "launched with the wrong grid");
}

#[gpui::test(iterations = 3)]
fn only_an_explicit_host_focus_request_leaves_a_local_file(cx: &mut TestAppContext) {
    use kade_protocol::api::catalog::FocusRequest;

    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    let tab = managed_pair(&mut desk, policy);
    let anchor = desk.state().focus.expect("terminal");
    let name = desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            app.workspace.select_view();
            app.workspace.panes()[&anchor].resource.clone()
        })
    });
    let file = super::file_panes::open_file(&mut desk);

    apply(&mut desk, Event::Catalog(snapshot(tab.clone(), 2, policy)));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.layout().focused(), Some(file));
        desk.driver.drain(anchor, cx).expect("earlier input");
    });

    let mut next = snapshot(tab, 3, policy);
    next.catalog.focus = Some(FocusRequest {
        block_id: session::scene_process(&name).block,
        revision: 3,
    });
    apply(&mut desk, Event::Catalog(next));
    desk.cx.simulate_keystrokes("k");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.focused_pane(), Some(anchor));
        assert!(app.workspace.file_block(file).is_some(), "file was closed");
        let sent = desk.driver.drain(anchor, cx).expect("shell input");
        assert!(sent.iter().any(|event| {
            event.key_event().is_some_and(|key| {
                key.text.as_deref() == Some("k") && key.action == KeyAction::Press
            })
        }));
    });
}

#[gpui::test(iterations = 3)]
fn a_managed_file_requires_a_permitted_raise_to_restore_its_float(cx: &mut TestAppContext) {
    use kade_protocol::api::window::{FloatingBounds, FloatingPane};

    for connected in [false, true] {
        let directory = tempfile::tempdir().expect("isolated host");
        let remote = Host::directory(directory.path()).expect("workspace directory");
        let mut desk = host::with_hosts(cx, [remote], false);
        let policy = "anchor_only";
        let mut tab = managed_pair(&mut desk, policy);
        let anchor = desk.state().focus.expect("terminal");
        let index = desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            let name = &app.workspace.panes()[&anchor].resource;
            tab.blocks.iter().position(|id| id == name).expect("anchor")
        });
        let file = super::file_panes::open_file(&mut desk);
        tab.floating.push(FloatingPane {
            pane: u8::try_from(index).unwrap(),
            splits: Vec::new(),
            bounds: FloatingBounds {
                x: 24,
                y: 24,
                width: 600,
                height: 350,
            },
            minimized: true,
        });
        apply(&mut desk, Event::Catalog(snapshot(tab, 2, policy)));
        if !connected {
            apply(&mut desk, Event::CatalogUnavailable);
        }

        desk.cx.update(|_, cx| {
            desk.driver.desktop.update(cx, |app, cx| {
                let before = app.workspace.layout().focused();
                assert_ne!(before, Some(file));
                assert_eq!(app.workspace.layout().last_minimized(), Some(anchor));
                app.focus_id(file, cx);
                assert_eq!(app.workspace.catalog().pending_write(TAB), connected);
                assert_eq!(
                    app.workspace.layout().focused(),
                    if connected { Some(file) } else { before }
                );
                assert_eq!(
                    app.workspace.layout().last_minimized(),
                    (!connected).then_some(anchor)
                );
            });
        });
    }
}

#[gpui::test]
fn only_a_confirmed_launch_can_set_the_name_of_an_unpublished_tab(cx: &mut TestAppContext) {
    for epoch in [RUN, NEXT_BOOT] {
        let directory = tempfile::tempdir().expect("isolated host");
        let remote = Host::directory(directory.path()).expect("workspace directory");
        let mut desk = host::with_hosts(cx, [remote], false);
        managed_pair(&mut desk, "auto_balance");
        desk.act(Builtin::NewTab);

        let (request, mut entry, process) = desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            let id = app.workspace.tabs().current().id;
            let tab = app.workspace.shared_layout(app.workspace.tabs().active());
            let terminal = session::scene_process(&tab.blocks[0]);
            let entry = session::scene_window(id, tab);
            (
                app.workspace
                    .catalog()
                    .write_in_flight(entry.id)
                    .expect("an active request")
                    .clone(),
                entry,
                terminal,
            )
        });
        let terminal = desk.state().focus.unwrap();
        let original = desk.cx.update(|_, cx| {
            desk.driver
                .desktop
                .read(cx)
                .workspace
                .catalog()
                .tab(TAB)
                .unwrap()
                .layout
                .name
                .clone()
        });
        entry.layout.automatic_name = false;
        let expected = if epoch == RUN {
            "Remote title"
        } else {
            &original
        };

        for name in ["Remote title", "Duplicate"] {
            entry.layout.name = name.to_owned();
            let version = CatalogVersion { epoch, revision: 2 };
            apply(
                &mut desk,
                Event::Structure(Reply::Registered {
                    terminal: PaneBinding {
                        pane: terminal,
                        process,
                    },
                    request: request.clone(),
                    entry: entry.clone(),
                    version,
                }),
            );

            desk.cx.update(|_, cx| {
                let app = desk.driver.desktop.read(cx);
                assert_eq!(
                    app.workspace.tabs().current().name,
                    expected,
                    "{epoch} sent {name}"
                );
            });
        }
    }
}

#[gpui::test]
fn a_peer_opens_moves_and_closes_the_same_file_block(cx: &mut TestAppContext) {
    use kade_client::api::request_id;
    use kade_protocol::BlockId;
    use kade_protocol::api::window::FileWindow;
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("shared.txt");
    fs::write(&path, "shared content").unwrap();
    let remote = Host::directory(root.path()).unwrap();
    let mut desk = host::with_hosts(cx, [remote], false);
    let tab = managed_pair(&mut desk, "anchor_only");
    let mut state = snapshot(tab, 2, "anchor_only");
    let block = BlockId(request_id().0);
    let mut layout = state.windows[0].layout.clone();
    layout.blocks.push(block);
    assert!(layout.tree.split(1, 2, SplitAxis::Vertical));
    state.catalog.file_windows.push(FileWindow {
        id: TAB,
        session: state.windows[0].session,
        revision: 2,
        files: [(block, path.to_str().unwrap().to_owned())].into(),
        layout,
        focused: Some(block),
    });
    state.validate().unwrap();
    apply(&mut desk, Event::Catalog(state.clone()));
    let file = desk.cx.update(|_, cx| {
        let workspace = &desk.driver.desktop.read(cx).workspace;
        let id = workspace.layout().focused().unwrap();
        assert_eq!(workspace.file_block(id).unwrap().label(), "shared.txt");
        assert_eq!(workspace.layout().ordered_panes()[2], id);
        id
    });
    state.catalog.version.revision = 3;
    state.catalog.file_windows[0].revision = 3;
    state.catalog.file_windows[0].layout.tree.swap_panes(1, 2);
    apply(&mut desk, Event::Catalog(state.clone()));
    desk.cx.update(|_, cx| {
        let workspace = &desk.driver.desktop.read(cx).workspace;
        assert_eq!(workspace.layout().ordered_panes()[1], file);
        assert_eq!(workspace.layout().focused(), Some(file));
    });
    state.catalog.version.revision = 4;
    state.catalog.file_windows.clear();
    apply(&mut desk, Event::Catalog(state));
    desk.cx.update(|_, cx| {
        let workspace = &desk.driver.desktop.read(cx).workspace;
        assert!(workspace.file_block(file).is_none());
        assert_eq!(workspace.layout().ordered_panes().len(), 2);
        assert!(workspace.focused_pane().is_some());
    });
}
