use super::tabs;
use crate::fixture::{self, Host};
use kade_client::api::{close_id, window_id};
use kade_client::host::Host as ClientHost;
use kade_client::workspace::{TabPosition, Workspace};
use kade_protocol::{ProcessRef, WindowId};

use kade_protocol::api::catalog::{Catalog, WorkspaceSnapshot};
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, ClientRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::{CloseTarget, SessionCreateReceipt, SessionView};
use kade_protocol::api::window::{
    FloatingBounds, FloatingEdit, TiledLayout, WindowCloseGuard, WindowView, window_move_range,
};
use kade_protocol::frame;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::{array, fs, slice};

fn activated(mut window: WindowView) -> WindowView {
    window.focus.is_active = true;
    window
}

fn create(socket: &Path) -> WindowView {
    fixture::json(socket, &["window", "new", "--focus=false"])
}

fn live_workspace(host: &Host, workspace: &mut Workspace) {
    let (catalog, windows) = fixture::observe(&host.socket)();
    workspace
        .update(&Arc::new(WorkspaceSnapshot { catalog, windows }.into()))
        .unwrap();
}

#[test]
fn client_moves_later_with_interleaved_sessions() {
    for creation in [
        &["One", "One", "One"][..],
        &["One", "Two", "One"],
        &["One", "Two", "One", "One"],
        &["Two", "One", "One"],
        &["One", "One", "Two"],
    ] {
        let host = Host::new();
        host.run(&["session", "new", "One"]);
        if creation.contains(&"Two") {
            host.run(&["session", "new", "Two"]);
        }
        let mut one = Vec::new();
        let mut two = Vec::new();
        for name in creation {
            let tab: WindowView = host.json(&["window", "new", "--session", name]);
            if *name == "One" {
                one.push(tab.id);
            } else {
                two.push(tab.id);
            }
        }

        let mut workspace = Workspace::default();
        live_workspace(&host, &mut workspace);
        let last = one.len() - 1;
        let edit = workspace
            .move_tabs(vec![one[last - 1]], TabPosition::After(one[last]))
            .unwrap()
            .expect("two tabs need to swap");
        ClientHost::socket(&host.socket)
            .unwrap()
            .edit_catalog(&edit)
            .unwrap();

        one.swap(last - 1, last);
        let actual: Vec<_> = fixture::observe(&host.socket)()
            .1
            .into_iter()
            .map(|tab| tab.id)
            .collect();
        one.extend(two);
        assert_eq!(actual, one, "{creation:?}");
    }
}

#[test]
fn client_moves_ungrouped_tabs_beside_the_exact_target_after_a_host_reorder() {
    let host = Host::new();
    host.run(&["session", "new", "Work"]);
    let anchor = create(&host.socket).id;
    let named: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let [near, external, retained, far]: [WindowId; 4] =
        array::from_fn(|_| create(&host.socket).id);
    let client = ClientHost::socket(&host.socket).unwrap();
    let mut workspace = Workspace::default();
    live_workspace(&host, &mut workspace);

    let target = TabPosition::After(anchor);
    host.edit(&ApiRequest::Window(WindowRequest::Move {
        selection: vec![external],
        before: Some(anchor),
    }));
    live_workspace(&host, &mut workspace);

    let move_tabs = |workspace: &mut Workspace, selection, position| {
        let edit = workspace.move_tabs(selection, position).unwrap().unwrap();
        client.edit_catalog(&edit).unwrap();
        live_workspace(&host, workspace);
    };
    let order = |workspace: &Workspace| {
        workspace
            .tabs()
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>()
    };
    move_tabs(&mut workspace, vec![far, near], target);
    assert_eq!(
        order(&workspace),
        [named.id, external, anchor, near, far, retained]
    );
    move_tabs(
        &mut workspace,
        vec![far, near],
        TabPosition::Before(external),
    );
    assert_eq!(
        order(&workspace),
        [named.id, near, far, external, anchor, retained]
    );

    assert!(
        workspace
            .move_tabs(vec![far, near], TabPosition::Before(external))
            .unwrap()
            .is_none()
    );
    for (selection, position) in [
        (vec![near], TabPosition::After(named.id)),
        (vec![near, named.id], TabPosition::Before(anchor)),
        (vec![near], TabPosition::Before(near)),
        (vec![near], TabPosition::After(window_id())),
        (vec![near, near], TabPosition::After(anchor)),
        (vec![], TabPosition::Before(anchor)),
    ] {
        assert!(workspace.move_tabs(selection, position).is_err());
    }
}

#[test]
fn a_stale_close_id_cannot_undo_a_later_close_of_the_same_tab() {
    let host = Host::new();
    let tab = create(&host.socket);
    let first = close_id();
    host.edit(&ApiRequest::Window(WindowRequest::Close {
        guard: WindowCloseGuard::Selection,
        at: host.version(),
        selection: vec![tab.id],
        client: None,
        close: first,
    }));
    let undo = ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Selection(first),
    });
    assert_eq!(host.tab(&undo), tab);
    host.run(&["window", "close", &tab.id.to_string()]);
    host.reject(&undo);
    assert_eq!(host.run(&["window", "list"]), "");
    assert_eq!(host.undo(&["window", "undo", &tab.id.to_string()]), tab);
}

#[test]
fn cli_moves_and_restores_a_noncontiguous_selection_in_one_revision() {
    let host = Host::new();
    let [a, b, c, d] = array::from_fn(|_| create(&host.socket));
    host.run(&[
        "window",
        "split",
        &b.id.to_string(),
        &b.layout.blocks[0].to_string(),
        "down",
        "--focus=false",
    ]);

    let mut next = fixture::observe(&host.socket);
    let (initial, tabs) = next();
    let b = &tabs[1];
    let pids = || {
        initial
            .terminals
            .iter()
            .map(|pane| tabs::pid(&host.socket, &pane.name))
            .collect::<Vec<_>>()
    };
    let original = pids();

    host.run(&[
        "window",
        "move",
        &d.id.to_string(),
        &b.id.to_string(),
        "--before",
        &a.id.to_string(),
    ]);
    let (moved, order) = next();
    assert_eq!(moved.version.revision, initial.version.revision + 1);
    assert_eq!(order, [b.clone(), d.clone(), a.clone(), c.clone()]);

    host.run(&["window", "close", &a.id.to_string(), &b.id.to_string()]);
    let (closed, visible) = next();
    assert_eq!(closed.version.revision, moved.version.revision + 1);
    assert_eq!(visible, [d, activated(c)]);
    assert_eq!(closed.terminals.len(), initial.terminals.len() - 3);

    host.run(&["window", "undo", &b.id.to_string()]);
    let (restored, reopened) = next();
    assert_eq!(restored.version.revision, closed.version.revision + 1);
    assert_eq!(reopened, order);
    assert_eq!(pids(), original);
    assert_eq!(
        serde_json::to_value(restored.terminals).unwrap(),
        serde_json::to_value(initial.terminals).unwrap()
    );
}
