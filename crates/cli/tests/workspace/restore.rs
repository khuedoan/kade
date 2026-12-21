use crate::fixture::{self, Host};
use crate::tabs::adopt_main;
use kade_client::api::request_id;
use kade_protocol::api::block::{PaneSplit, PaneTarget};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, BlockRequest, WindowRequest};
use kade_protocol::api::window::{
    FloatingBounds, FloatingEdit, FloatingPane, MoveDestination, MoveFocus, MoveSource,
    PanePercent, SplitAxis, SplitDirection, WindowView,
};
use kade_protocol::terminal::AttachMode;
use kade_protocol::{ErrorCode, Rejection, WindowId, frame};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;

fn floating_group(host: &Host, id: WindowId, bounds: FloatingBounds) {
    let tab = host.tab(&fixture::new_tab(id));
    let anchor = host.name(tab.layout.blocks[0]);
    let launch = |target| host.tab(&fixture::launch(target));

    for pane in ["notes", "logs"] {
        let tab = launch(PaneTarget::Split(PaneSplit {
            id,
            pane: pane.into(),
            anchor: host.process(&anchor).into(),
            direction: SplitDirection::Right,
            bounds: Some(bounds),
            percent: None,
        }));

        assert!(
            tab.layout
                .floating
                .iter()
                .any(|entry| tab.layout.blocks[usize::from(entry.pane)] == host.blocks([pane])[0])
        );
    }

    let split = launch(PaneTarget::Split(PaneSplit {
        id,
        pane: "diff".into(),
        anchor: host.process("notes").into(),
        direction: SplitDirection::Down,
        percent: Some(PanePercent::try_from(40).unwrap()),
        bounds: None,
    }));
    let floating = split.layout.floating.iter();
    assert_eq!(
        floating.map(|group| 1 + group.splits.len()).sum::<usize>(),
        3
    );
    assert_eq!(split.layout.floating[0].splits, [3]);
}

#[test]
fn floating_layout_survives_restart_and_a_moved_pane_cannot_edit_its_old_tab() {
    let host = Host::persistent();
    let source: WindowId = "12345678123456781234567812345678".parse().unwrap();
    let target: WindowId = "12345678123456781234567812345679".parse().unwrap();
    let bounds = FloatingBounds {
        x: 180,
        y: 120,
        width: 600,
        height: 400,
    };
    floating_group(&host, source, bounds);

    let command = |edit| ApiRequest::Window(WindowRequest::Layer { id: source, edit });
    let edit = |edit| host.edit(&command(edit));

    let moved = FloatingBounds {
        x: 90,
        height: 360,
        ..bounds
    };
    edit(FloatingEdit::Bounds {
        pane: host.process("diff"),
        bounds: moved,
    });

    edit(FloatingEdit::MinimizeAll);
    edit(FloatingEdit::Raise {
        pane: host.process("notes"),
    });

    let expected = [
        FloatingPane {
            splits: Vec::new(),
            pane: 2,
            bounds,
            minimized: true,
        },
        FloatingPane {
            splits: vec![3],
            pane: 1,
            bounds: moved,
            minimized: false,
        },
    ];

    assert_eq!(
        fixture::catalog_tab(&host.socket, source)
            .unwrap()
            .layout
            .floating,
        expected
    );

    let host = host.restart();
    assert_eq!(
        fixture::catalog_tab(&host.socket, source)
            .unwrap()
            .layout
            .floating,
        expected
    );

    let detach = ApiRequest::Block(BlockRequest::Move {
        focus: MoveFocus::Follow,
        request_id: request_id(),
        pane: host.process("notes"),
        from: MoveSource::Window(source),
        to: MoveDestination::NewWindow { id: target },
    });
    let stream = host.open(COMMAND, &serde_json::to_vec(&detach).unwrap());
    let replies = fixture::read_records::<PlacementReceipt>(stream).unwrap();
    let [receipt] = replies.as_slice() else {
        panic!("Expected one move receipt, got {}", replies.len());
    };

    assert_eq!(receipt.destination.layout.blocks, host.blocks(["notes"]));
    assert_eq!(receipt.destination.layout.floating, [] as [FloatingPane; 0]);

    host.reject(&command(FloatingEdit::Bounds {
        pane: host.process("notes"),
        bounds,
    }));
    assert_eq!(
        fixture::catalog_tab(&host.socket, target).unwrap(),
        receipt.destination
    );

    let remaining = FloatingPane {
        pane: 1,
        ..expected[0].clone()
    };
    let promoted = FloatingPane {
        pane: 2,
        splits: Vec::new(),
        bounds: moved,
        minimized: false,
    };

    let source = fixture::catalog_tab(&host.socket, source).unwrap().layout;
    assert_eq!(source.blocks[2], host.blocks(["diff"])[0]);
    assert_eq!(source.floating, [remaining, promoted]);
}

#[test]
fn shutdown_interrupts_resumable_viewers_but_detaches_a_tty_cleanly() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let mut tty = fixture::attach_stream(&socket, AttachMode::Plain, "main");
    let mut desktop = fixture::attach_stream(&socket, AttachMode::Watch, "main");
    fixture::wait_for("both viewers to attach", || {
        fixture::run(&socket, &["terminals"])
            .lines()
            .any(|line| {
                let mut row = line.split('\t');
                row.next() == Some("main") && row.nth(1) == Some("2")
            })
            .then_some(())
    });

    host.stop();
    let last_frame = |stream: &mut UnixStream| loop {
        let (op, data) = frame::read_frame(stream).unwrap();
        if matches!(op, b'x' | b'e') {
            break (op, data);
        }
    };

    assert_eq!(last_frame(&mut tty), (b'x', vec![]));
    let (op, data) = last_frame(&mut desktop);
    assert_eq!(op, b'e');
    assert_eq!(
        Rejection::decode(&data).unwrap().code,
        ErrorCode::AttachmentClosed
    );
}

#[test]
fn named_host_sessions_keep_tab_membership_after_restart() {
    let host = Host::persistent();
    let session: Value = host.json(&["session", "new"]);
    let id = session["id"].as_str().unwrap();
    let automatic = session["name"].as_str().unwrap();
    let words: [&str; 2] = automatic.split_once('-').unwrap().into();
    assert!(
        words
            .iter()
            .all(|word| !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase()))
    );

    let grouped: Value = host.json(&["window", "new", "--session", id]);
    let tab = grouped["id"].as_str().unwrap();
    let shell = grouped["layout"]["blocks"][0].as_str().unwrap();
    assert_eq!(grouped["session"], id);
    host.run(&["session", "rename", id, "Release"]);

    let host = host.restart();
    let sessions: Value = host.json(&["session", "list"]);
    assert_eq!(sessions, json!({"id": id, "name": "Release"}));
    let restored: Value = host.json(&["window", "list"]);
    assert_eq!(restored["id"], tab);
    assert_eq!(restored["session"], id);
    assert_eq!(restored["layout"]["blocks"][0], shell);

    let moved: Value = host.json(&["window", "session", "--none", tab]);
    assert!(moved["session"].is_null());
    assert_eq!(moved["layout"], restored["layout"]);

    host.run(&["session", "delete", id]);
    assert_eq!(host.run(&["session", "list"]), "");
    host.stop();
}
