use crate::fixture::{self, Host};
use kade_client::api::{close_id, request_id};
use kade_protocol::api::block::{LaunchOptions, TerminalBinding, TerminalResource};
use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, ClientRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{CloseTarget, UndoSelector};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, SplitAxis, SplitSide, TiledLayout,
    WindowLayout, WindowView,
};
use kade_protocol::{Rejection, RequestId, WindowId, frame};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn restoring_a_tab_title_preserves_its_shells() {
    let host = Host::new();
    let id: WindowId = "a".repeat(32).parse().unwrap();
    let create = fixture::new_tab(id);
    let before = host.tab(&create);
    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id,
        name: Some("Pinned".into()),
    }));
    let reset = ApiRequest::Window(WindowRequest::Rename { id, name: None });
    host.edit(&reset);
    let after = host.tab(&create);
    assert!(after.layout.automatic_name);
    assert_ne!(after.layout.name, "Pinned");
    assert_eq!(after.layout.blocks, before.layout.blocks);
    host.edit(&reset);
    assert_eq!(host.tab(&create).layout.name, after.layout.name);
}

#[test]
fn closed_tab_keeps_its_identity_until_undo() {
    let host = Host::new();
    let id: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let created = host.tab(&fixture::new_tab(id));
    host.edit(&fixture::close_tab(&host.socket, id));

    let adoption = ApiRequest::Window(WindowRequest::Create {
        id,
        layout: WindowLayout {
            name: "An unrelated tab".into(),
            automatic_name: false,
            blocks: vec![host.process("main")],
            tree: TiledLayout::Pane { pane: 0 },
            floating: Vec::new(),
        },
        before: None,
    });
    host.reject(&adoption);

    assert_eq!(
        host.tab(&fixture::resolve_undo(&host, None, UndoSelector::Window(id)).unwrap()),
        created,
        "Undo restored a different tab"
    );
}

#[test]
fn undo_pane_reopens_a_tab_emptied_by_a_move() {
    let host = Host::new();
    let source: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let destination: WindowId = "0123456789abcdef0123456789abcde0".parse().unwrap();
    let close = close_id();

    let first = host.tab(&fixture::new_tab(source)).layout.blocks[0];
    let second = "other-shell".to_owned();
    host.tab(&fixture::split(
        source,
        &second,
        host.process(&host.name(first)),
        SplitAxis::Horizontal,
    ));

    host.tab(&fixture::new_tab(destination));

    host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
        at: host.version(),
        client: None,
        source,
        terminals: vec![host.process(&host.name(first))],
        close,
    }));

    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id: source,
        name: Some("Moved work".into()),
    }));
    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id: destination,
        name: Some("Tab 2".into()),
    }));

    host.tab(&ApiRequest::Block(BlockRequest::Move {
        focus: MoveFocus::Follow,
        request_id: request_id(),
        pane: host.process(&second),
        from: MoveSource::Window(source),
        to: MoveDestination::Split(MoveSplit {
            id: destination,
            anchor: None,
            axis: SplitAxis::Horizontal,
            side: SplitSide::After,
            ratio: None,
        }),
    }));

    let restored = host.tab(&ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Blocks(close),
    }));
    assert_eq!(restored.id, source);
    assert_eq!(restored.layout.blocks, [first]);
    assert_ne!(restored.layout.name, "Tab 2");

    let destination = fixture::catalog_tab(&host.socket, destination).unwrap();
    assert!(
        destination
            .layout
            .blocks
            .contains(&host.blocks([&second])[0])
    );
}

#[test]
fn cli_tab_workflow_keeps_the_same_layout_after_undo() {
    let host = Host::new();
    let command = |args: &[&str]| host.run(args);
    let created: WindowView = serde_json::from_str(&command(&["window", "new"])).unwrap();
    let id = &created.id.to_string();
    let first = &created.layout.blocks[0].to_string();

    let split: WindowView =
        serde_json::from_str(&command(&["window", "split", id, first, "down"])).unwrap();
    assert_eq!(split.layout.blocks.len(), 2);
    assert_eq!(split.layout.blocks[0], created.layout.blocks[0]);
    assert!(matches!(
        split.layout.tree,
        TiledLayout::Split {
            axis: SplitAxis::Vertical,
            ..
        }
    ));

    command(&["window", "rename", id, "Test run"]);
    let listed: WindowView = serde_json::from_str(&command(&["window", "list"])).unwrap();
    assert_eq!(listed.id, created.id);
    assert_eq!(listed.layout.name, "Test run");

    command(&["window", "close", id]);
    assert_eq!(command(&["window", "list"]), "");

    let reply: RestoreReceipt = serde_json::from_str(&command(&["window", "undo", id])).unwrap();
    let [restored] = reply.windows.try_into().unwrap();
    assert_eq!(restored.id, created.id);
    assert_eq!(restored.layout.blocks, split.layout.blocks);
    assert_eq!(restored.layout.tree, split.layout.tree);
}
