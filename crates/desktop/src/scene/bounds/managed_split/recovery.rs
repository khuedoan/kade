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
