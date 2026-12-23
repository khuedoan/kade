//! A receipt confirms the write and orders it against the catalog.

use super::{Event, Peer, accept, command, dispatch, finish_edit, pane_workspace};
use crate::session::TEST_BOOT;
use anyhow::{Context as _, Result};
use async_channel::TryRecvError;
use kade_client::PaneBinding;
use kade_client::host::Registration;
use kade_client::session::structure::{Change, LaunchDirectory, LaunchTarget, Reply, Submission};
use kade_client::workspace::work::Dispatch;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::{CatalogVersion, PlacementReceipt};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{PROBE, launch};
use kade_protocol::api::request::{ApiRequest, WindowRequest};
use kade_protocol::api::server::{HostBuild, ServerInfo};
use kade_protocol::api::session::SessionScope;
use kade_protocol::api::window::{
    LayoutEdit, PanePlacement, WindowFocus, WindowLayout, WindowView,
};
use kade_protocol::terminal::{Address, CURSOR, GridSize, PendingAttachment, Position};
use kade_protocol::{BootId, ErrorCode, WindowId, frame};
use std::num::NonZeroU128;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread;

/// The boot ID of the process in the launch receipt.
const EPOCH: BootId = BootId(NonZeroU128::new(0x0101_0101_0101_0101_0101_0101_0101_0101).unwrap());

const TAB: WindowId = WindowId(NonZeroU128::MAX);

fn swap() -> LayoutEdit {
    LayoutEdit::Place {
        placement: PanePlacement::Swap,
        pane: super::super::scene_process("left"),
        target: super::super::scene_process("right"),
    }
}

#[test]
fn only_a_single_receipt_confirms_an_edit() -> Result<()> {
    let receipt = br#"{"epoch":"00000000000000000000000000000001","revision":5}"#.as_slice();
    let denied = ErrorCode::Rejected.encode("Denied");
    for (replies, saved) in [
        (&[(b't', receipt), (b'x', b"")][..], true),
        (&[(b't', receipt), (b't', receipt)], false),
        (
            &[
                (
                    b't',
                    br#"{"epoch":"00000000000000000000000000000002","revision":5}"#,
                ),
                (b'x', b""),
            ],
            false,
        ),
        (&[(b'x', b"")], false),
        (&[(b'e', denied.as_slice())], false),
        (&[], false),
    ] {
        let mut view = pane_workspace(TAB, TEST_BOOT, &["left", "right"])?;
        let edit = view.edit_layout(TAB, swap())?;
        let peer = Peer::start(|host, tx| dispatch(&view, &host, edit.submission, tx))?;
        let mut stream = peer.discover()?;
        let expected = ApiRequest::Window(WindowRequest::Arrange {
            placement: PanePlacement::Swap,
            id: TAB,
            pane: super::super::scene_process("left"),
            target: super::super::scene_process("right"),
        });
        assert_eq!(command(&mut stream)?, serde_json::to_value(expected)?);
        for (op, body) in replies {
            frame::write_frame(&mut stream, *op, body)?;
        }
        drop(stream);

        let result = finish_edit(&mut view, &peer)?;
        assert_eq!(result.window, TAB);
        if saved {
            assert!(matches!(result.result?, Change::Updated));
            assert!(view.pending_write(TAB));
            for revision in [4, 5] {
                let mut next = (**view.workspace().unwrap()).clone();
                next.catalog.version.revision = revision;
                view.update(&Arc::new(next.into())).unwrap();
                assert_eq!(view.pending_write(TAB), revision < 5);
            }
        } else {
            assert!(result.result.is_err());
        }
        peer.assert_idle();
    }
    Ok(())
}

fn accept_launch(peer: &Peer) -> Result<(UnixStream, launch::Checked)> {
    let mut stream = accept(&peer.listener)?;
    assert_eq!(
        frame::read_frame(&mut stream)?,
        (PROBE, WORKSPACE_PROTOCOL.to_be_bytes().to_vec())
    );
    let info = ServerInfo {
        protocol: WORKSPACE_PROTOCOL,
        epoch: EPOCH,
        host_name: None,
        host_build: HostBuild {
            version: "test".into(),
            source: None,
        },
    };
    frame::write_frame(&mut stream, PROBE, &serde_json::to_vec(&info)?)?;

    let (op, bytes) = frame::read_frame(&mut stream)?;
    assert_eq!(op, launch::LAUNCH_ATTACH);
    Ok((stream, launch::decode(&bytes, EPOCH)?))
}

#[test]
fn a_launch_delivers_the_tab_and_revision_in_one_event() -> Result<()> {
    let process = Address::decode(&[1; 48])?;
    let mut view = pane_workspace(TAB, EPOCH, &[])?;
    let target = LaunchTarget::Window {
        session: SessionScope::Ungrouped,
        directory: LaunchDirectory::Default,
    };
    let launch = view.launch_pane(TAB, crate::test_pane(1), target)?;
    let worker = launch.worker;
    let Submission::Send(ready) = launch.submission else {
        panic!("expected an immediate launch");
    };
    let request = ready.request().clone();
    let size = GridSize {
        columns: 111,
        rows: 37,
    };
    let saved = CatalogVersion {
        epoch: EPOCH,
        revision: 7,
    };
    let cursor = Position::new([9; 16], 23);
    let tab = WindowView {
        focus: WindowFocus::new(process.block),
        id: TAB,
        session: None,
        layout: WindowLayout {
            blocks: vec![process.block],
            ..super::tab()
        },
    };

    let (peer, _terminal) = thread::scope(|scope| -> Result<_> {
        let peer = Peer::start(|host, events| {
            assert!(matches!(
                view.dispatch_structure(
                    &host,
                    ready,
                    |_| size.try_into().unwrap(),
                    |_| unreachable!()
                ),
                Dispatch::Viewer
            ));

            scope.spawn(move || {
                let Some((_, Registration::Started(stream))) =
                    worker.register("shell", || true, |reply| events.send_blocking(Event::Structure(reply)).is_ok())
                else {
                    panic!("missing attachment");
                };
                assert!(matches!(stream.pending, PendingAttachment { first: (CURSOR, bytes), .. } if bytes == cursor.encode()));
            });
        })?;

        let (mut stream, checked) = accept_launch(&peer)?;
        assert_eq!(
            GridSize::from(checked.create.context("unexpected lookup")?.grid),
            size
        );
        launch::acknowledge(
            &mut stream,
            checked.request_id,
            PlacementReceipt {
                version: saved,
                terminal: TerminalBinding {
                    name: checked.pane,
                    process,
                },
                destination: tab.clone(),
            },
        )?;
        frame::write_frame(&mut stream, CURSOR, &cursor.encode())?;
        Ok((peer, stream))
    })?;

    let Event::Structure(Reply::Registered {
        terminal,
        request: received,
        entry,
        version,
    }) = peer.event()?
    else {
        panic!("expected one versioned registration");
    };
    assert_eq!(
        terminal,
        PaneBinding {
            pane: crate::test_pane(1),
            process
        }
    );
    assert!(received.matches(&request), "lost the request identity");
    assert_eq!(entry, tab);
    assert_eq!(version.epoch, saved.epoch);
    assert_eq!(version.revision, saved.revision);
    assert!(
        matches!(peer.events.try_recv(), Err(TryRecvError::Closed)),
        "unexpected second completion"
    );
    peer.assert_idle();
    Ok(())
}
