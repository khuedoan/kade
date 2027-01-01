//! A refused launch and a lost catalog must preserve the other clients' work.

use super::{
    Builtin, Event, First, Host, REFRESH, TAB, WindowLayout, apply, failed_launch, host,
    managed_pair, snapshot,
};
use crate::layout;
use crate::scene::State;
use crate::session::{
    SceneViewer, catalog, refused, scene_process, scene_window, test_session, test_tab,
};
use gpui::{Modifiers, TestAppContext, point, px};
use kade_client::PaneBinding;
use kade_client::session::structure::Reply;
use kade_config::commands::{Direction, SplitStep};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::{SplitDirection, SplitRatio};

#[gpui::test(iterations = 3)]
fn a_rejected_split_keeps_another_clients_resize(cx: &mut TestAppContext) {
    for first in [First::Catalog, First::Receipt] {
        let directory = tempfile::tempdir().expect("isolated host");
        let remote = Host::directory(directory.path()).expect("workspace directory");
        let mut desk = host::with_hosts(cx, [remote], false);
        let policy = "anchor_only";
        let mut host = managed_pair(&mut desk, policy);
        let before = desk.state();

        desk.act(Builtin::Split(SplitDirection::Right));
        let new = desk.state().focus.expect("optimistic split");
        let request = desk.cx.update(|_, cx| {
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
            host.tree
                .resize_divider(0, 1, SplitRatio::from_percent(65).unwrap())
        );
        let update = Event::Catalog(snapshot(host.clone(), 2, policy));
        let closed = failed_launch(&mut desk, new, Some(request.clone()));
        let refusal = Event::Structure(Reply::Edited(request, Err(refused("Save failed"))));
        let events = match first {
            First::Catalog => [update, refusal, closed],
            First::Receipt => [refusal, closed, update],
        };

        for event in events {
            let rejected = matches!(&event, Event::Structure(_));
            apply(&mut desk, event);
            if rejected {
                assert_eq!(
                    desk.state().panes.len(),
                    2,
                    "the rejected split is still visible"
                );
            }
        }

        let current = desk.state();
        assert_eq!(current.focus, before.focus);
        assert_eq!(current.panes.len(), 2);
        assert!(
            current.panes[0].tile.right > before.panes[0].tile.right,
            "missed the remote resize"
        );
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert_eq!(app.workspace.shared_layout(0).tree, host.tree);
            assert_eq!(app.feedback.current_message(), Some("Save failed"));
        });
    }
}

#[gpui::test]
fn a_rejected_split_keeps_a_pane_moved_to_another_session(cx: &mut TestAppContext) {
    use super::super::HostEvent;
    use super::{SplitAxis, SplitPolicy, TiledLayout};
    use kade_protocol::terminal::Input;

    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    let source = managed_pair(&mut desk, policy);
    let destination = test_tab("receiving");
    let receiving = WindowLayout {
        name: "Receiving".into(),
        automatic_name: false,
        blocks: vec!["receiver".into()],
        tree: TiledLayout::Pane { pane: 0 },
        floating: Vec::new(),
    };
    let placed = |receiving, revision| receiving_session(source.clone(), receiving, revision);
    apply(&mut desk, Event::Catalog(placed(receiving.clone(), 2)));
    let select = |desk: &mut super::Workspace, process| {
        desk.cx.update(|_, cx| {
            desk.driver
                .desktop
                .update(cx, |app, cx| app.focus_host_pane(process, cx));
        });
    };
    select(&mut desk, scene_process("receiver"));
    select(&mut desk, scene_process(&source.blocks[1]));

    desk.act(Builtin::Split(SplitDirection::Right));
    let split = desk.state().focus.expect("new split");
    let (request, name) = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        (
            app.workspace
                .catalog()
                .write_in_flight(TAB)
                .unwrap()
                .clone(),
            app.workspace.panes()[&split].resource.clone(),
        )
    });
    let failed = failed_launch(&mut desk, split, Some(request.clone()));
    let send = |desk: &mut super::Workspace, bytes: &[u8]| {
        desk.cx.update(|_, cx| {
            desk.driver.desktop.update(cx, |app, cx| {
                app.workspace
                    .send_text_bytes(&app.settings, bytes.to_vec(), cx)
            })
        })
    };
    assert!(send(&mut desk, b"discard after failure"));
    let process = scene_process(&name);
    let mut receiving = receiving;
    receiving.blocks.push(name);
    assert!(receiving.tree.insert_split(
        0,
        1,
        SplitAxis::Horizontal.into(),
        SplitPolicy::AnchorOnly
    ));
    apply(&mut desk, Event::Catalog(placed(receiving, 3)));
    select(&mut desk, process);
    assert_eq!(desk.state().focus, Some(split));

    apply(
        &mut desk,
        Event::Structure(Reply::Edited(request, Err(refused("Lost split reply")))),
    );
    apply(&mut desk, failed);

    assert_eq!(desk.state().tab, destination);
    assert_eq!(desk.state().focus, Some(split));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(
            app.workspace.panes()[&split]
                .scene_viewer
                .as_ref()
                .and_then(SceneViewer::watched_process),
            Some(process),
        );
    });

    desk.reply(split, HostEvent::Ready);
    assert!(!send(&mut desk, b"blocked until acknowledgement"));
    desk.cx.simulate_keystrokes("escape");
    assert!(send(&mut desk, b"new input"));
    let bytes = desk.cx.update(|_, cx| {
        desk.driver
            .drain(split, cx)
            .unwrap()
            .into_iter()
            .filter_map(|input| match input {
                Input::UserBytes(bytes) => Some(bytes),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(bytes, [b"new input".to_vec()]);
}

fn receiving_session(
    source: WindowLayout<String>,
    receiving: WindowLayout<String>,
    revision: u64,
) -> WorkspaceSnapshot {
    use super::RUN;
    use kade_protocol::api::session::SessionView;
    use serde_json::json;

    let scope = test_session("receiving");
    let panes: Vec<_> = source
        .blocks
        .iter()
        .map(|name| json!({ "name": name }))
        .chain(
            receiving
                .blocks
                .iter()
                .map(|name| json!({ "name": name, "session": scope })),
        )
        .collect();
    let mut raw = catalog(RUN, revision, &json!(panes));
    raw["split_policy"] = json!("anchor_only");
    raw["sessions"] = json!([SessionView {
        id: scope,
        name: "Receiving".into(),
    }]);
    let mut entry = scene_window(test_tab("receiving"), receiving);
    entry.session = Some(scope);

    WorkspaceSnapshot {
        catalog: serde_json::from_value(raw).expect("valid catalog for two sessions"),
        windows: vec![scene_window(TAB, source), entry],
    }
}

#[gpui::test]
fn a_duplicate_split_rejection_keeps_the_next_launch_and_its_focus(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    managed_pair(&mut desk, "anchor_only");

    desk.act(Builtin::Split(SplitDirection::Right));
    let failed_pane = desk.state().focus.unwrap();
    let request = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        app.workspace
            .catalog()
            .write_in_flight(TAB)
            .unwrap()
            .clone()
    });
    let failed = failed_launch(&mut desk, failed_pane, Some(request.clone()));

    desk.act(Builtin::Focus(Direction::Left));
    assert_ne!(desk.state().focus, Some(failed_pane));
    desk.act(Builtin::Split(SplitDirection::Down));
    let next = desk.state().focus.unwrap();
    assert_ne!(next, failed_pane);
    desk.cx.update(|_, cx| {
        assert!(desk.driver.take_launch_size(next, cx).is_none());
    });

    let refusal = Event::Structure(Reply::Edited(
        request.clone(),
        Err(refused("Split refused")),
    ));
    apply(&mut desk, refusal);
    let after = desk.state();
    assert_eq!(after.panes.len(), 3);
    assert_eq!(after.focus, Some(next));
    desk.cx.update(|_, cx| {
        assert!(desk.driver.take_launch_size(next, cx).is_some());
    });

    apply(&mut desk, failed);
    apply(
        &mut desk,
        Event::Structure(Reply::Edited(request, Err(refused("Stale reply")))),
    );
    assert_eq!(desk.state().focus, Some(next));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.feedback.current_message(), Some("Split refused"));
        assert!(desk.driver.take_launch_size(next, cx).is_none());
    });
}

#[gpui::test(iterations = 3)]
fn disconnect_keeps_a_local_file_divider_under_the_pointer(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let tab = managed_pair(&mut desk, "anchor_only");
    super::super::file_panes::open_file(&mut desk);

    let top = desk.state().panes[1].tile;
    let x = desk.bounds("file-tile-3").center().x;
    let grip = point(x, px(layout::logical_pixels(top.bottom)));
    let end = point(x, grip.y + px(60.));
    desk.grab(grip);
    desk.drag_to(end, Modifiers::none());
    let live = desk.state().panes[1].tile;
    assert!(live.bottom > top.bottom, "file did not resize");

    apply(&mut desk, Event::CatalogUnavailable);
    assert_eq!(desk.state().panes[1].tile, live, "dropped a local drag");
    desk.release(end, Modifiers::none());
    assert_eq!(desk.state().panes[1].tile, live);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.shared_layout(0), tab);
        assert!(!app.workspace.catalog().pending_write(TAB));
    });
}

#[gpui::test(iterations = 3)]
fn disconnect_cancels_a_shared_divider_and_restores_both_grids(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    managed_pair(&mut desk, "anchor_only");
    desk.refresh(REFRESH);
    let before = desk.state();
    let center = before.sidebar_width + before.panes[0].tile.right;
    let grip = point(px(layout::logical_pixels(center)), px(220.));
    let end = point(grip.x + px(60.), grip.y);
    desk.grab(grip);
    desk.drag_to(end, Modifiers::none());
    assert_ne!(desk.state().panes[0].grid, before.panes[0].grid);

    let check_restored = |current: &State| {
        assert_eq!(current.panes.len(), before.panes.len());
        for (pane, initial) in current.panes.iter().zip(&before.panes) {
            assert_eq!(pane.id, initial.id);
            assert_eq!(pane.tile, initial.tile);
            assert_eq!(pane.grid, initial.grid);
        }
    };

    apply(&mut desk, Event::CatalogUnavailable);
    check_restored(&desk.state());

    desk.release(end, Modifiers::none());
    check_restored(&desk.state());
}

#[gpui::test(iterations = 3)]
fn reconnect_before_a_canceled_split_finishes_keeps_the_new_catalog(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    let mut tab = managed_pair(&mut desk, policy);
    let before = desk.state();

    desk.act(Builtin::Resize(SplitStep::Grow));
    desk.act(Builtin::Split(SplitDirection::Right));
    let split = desk.state().focus.expect("queued split");
    desk.cx
        .update(|_, cx| assert!(desk.driver.take_launch_size(split, cx).is_none()));
    let canceled = failed_launch(&mut desk, split, None);
    apply(&mut desk, Event::CatalogUnavailable);

    tab.tree.swap_panes(0, 1);
    apply(&mut desk, Event::Catalog(snapshot(tab.clone(), 2, policy)));
    apply(&mut desk, canceled);

    let after = desk.state();
    assert_eq!(after.panes.len(), 2);
    assert_eq!(after.focus, before.focus);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.shared_layout(0).tree, tab.tree);
        assert!(!app.workspace.catalog().pending_write(TAB));
    });
}

#[gpui::test(iterations = 3)]
fn keyboard_resize_works_from_both_sides_of_an_offline_file_split(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let tab = managed_pair(&mut desk, "anchor_only");
    let terminal = desk.state().focus;
    super::super::file_panes::open_file(&mut desk);
    apply(&mut desk, Event::CatalogUnavailable);

    let initial = desk.bounds("file-tile-3");
    desk.act(Builtin::Resize(SplitStep::Grow));
    let larger = desk.bounds("file-tile-3");
    assert!(larger.top() < initial.top());
    desk.act(Builtin::Focus(Direction::Up));
    assert_eq!(desk.state().focus, terminal);
    desk.act(Builtin::Resize(SplitStep::Grow));
    assert!(
        desk.bounds("file-tile-3").top() > larger.top(),
        "terminal lost its local separator"
    );

    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.shared_layout(0), tab);
        assert!(!app.workspace.catalog().pending_write(TAB));
    });
}

#[gpui::test(iterations = 3)]
fn a_published_split_with_a_lost_reply_watches_the_original_terminal(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    managed_pair(&mut desk, policy);

    desk.act(Builtin::Split(SplitDirection::Right));
    let id = desk.state().focus.expect("requested split");
    let (request, tab) = desk.cx.update(|_, cx| {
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
    apply(&mut desk, Event::Catalog(snapshot(tab.clone(), 2, policy)));
    let failed = failed_launch(&mut desk, id, Some(request.clone()));
    let stale = failed_launch(&mut desk, id, None);
    let lost = refused("Lost reply");
    apply(
        &mut desk,
        Event::Structure(Reply::Edited(request, Err(lost))),
    );
    apply(&mut desk, failed);
    apply(&mut desk, stale);

    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.shared_layout(0), tab);
        assert!(!app.workspace.catalog().pending_write(TAB));
        let pane = &app.workspace.panes()[&id];
        let retry = pane
            .scene_viewer
            .as_ref()
            .expect("no stream after a lost reply");
        assert_eq!(retry.watched_process(), Some(scene_process(&pane.resource)));
    });
    assert_eq!(desk.state().focus, Some(id));
    assert_eq!(desk.state().panes.len(), 3);
}

#[gpui::test(iterations = 3)]
fn a_creation_skipped_by_the_catalog_leaves_no_orphaned_edits(cx: &mut TestAppContext) {
    use kade_protocol::api::window::{SplitAxis, SplitPolicy};

    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    let mut original = managed_pair(&mut desk, policy);
    desk.act(Builtin::NewTab);
    let new = desk.state().focus.expect("new pane");
    let (tab, request) = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let tab = app.workspace.tabs().current().id;
        original
            .blocks
            .push(app.workspace.panes()[&new].resource.clone());
        let request = app
            .workspace
            .catalog()
            .write_in_flight(tab)
            .expect("an active request")
            .clone();
        (tab, request)
    });

    assert!(original.tree.insert_split(
        1,
        2,
        SplitAxis::Horizontal.into(),
        SplitPolicy::AnchorOnly
    ));
    apply(&mut desk, Event::Catalog(snapshot(original, 3, policy)));
    apply(
        &mut desk,
        Event::Structure(Reply::Edited(request, Err(refused("late reply")))),
    );

    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.tabs().len(), 1);
        assert!(app.workspace.layout().contains(new));
        assert!(
            !app.workspace.catalog().accepts_split(tab),
            "a closed tab still accepts splits"
        );
        assert!(
            !app.workspace.catalog().pending_write(tab),
            "a closed tab still owns an edit"
        );
        assert_eq!(app.feedback.current_message(), None);
    });
}

#[gpui::test(iterations = 3)]
fn a_catalog_rename_beats_an_older_launch_receipt(cx: &mut TestAppContext) {
    use kade_protocol::api::catalog::CatalogVersion;

    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let policy = "anchor_only";
    managed_pair(&mut desk, policy);
    desk.act(Builtin::Split(SplitDirection::Right));
    let (request, mut latest) = desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        (
            app.workspace
                .catalog()
                .write_in_flight(TAB)
                .expect("an active request")
                .clone(),
            snapshot(app.workspace.shared_layout(0), 3, policy),
        )
    });
    let receipt = latest.windows[0].clone();
    let process = latest
        .catalog
        .terminal(*receipt.layout.blocks.last().unwrap())
        .unwrap()
        .process(latest.catalog.version.epoch);
    let entry = &mut latest.windows[0];
    let terminal = desk.state().focus.unwrap();
    entry.layout.name = "Build".into();
    entry.layout.automatic_name = false;

    apply(&mut desk, Event::Catalog(latest));
    apply(
        &mut desk,
        Event::Structure(Reply::Registered {
            terminal: PaneBinding {
                pane: terminal,
                process,
            },
            request,
            entry: receipt,
            version: CatalogVersion {
                epoch: super::RUN,
                revision: 2,
            },
        }),
    );
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.tabs().current().name, "Build");
        assert!(!app.workspace.catalog().pending_write(TAB));
    });
}

#[gpui::test(iterations = 3)]
fn a_delayed_new_tab_action_cannot_fall_back_to_an_offline_launch(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = host::with_hosts(cx, [remote], false);
    let tab = managed_pair(&mut desk, "anchor_only");
    apply(&mut desk, Event::CatalogUnavailable);

    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.new_tab(Some("/work".into()), cx);
            assert_eq!(app.workspace.tabs().len(), 1);
            assert_eq!(app.workspace.shared_layout(0), tab);
            assert_eq!(app.workspace.panes().len(), 2);
        });
    });
}
