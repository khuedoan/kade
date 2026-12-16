//! A failed create and the later lookup must never send two creates.

use super::{discover, host};
use crate::Error;
use crate::api::CommandSession;
use crate::api::tests::{EPOCH, OTHER, process};
use anyhow::Result;
use kade_protocol::api::block::{PaneTarget, TerminalBinding};
use kade_protocol::api::catalog::{CatalogVersion, PlacementReceipt};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::framing::launch::{LAUNCH_ATTACH, Request};
use kade_protocol::api::framing::{PROBE, launch};
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::{CURSOR, Geometry, Position};
use kade_protocol::{BootId, ErrorCode, RequestId, frame};
use serde_json::json;
use std::io::{self, Cursor, Read as _, Write};

fn request() -> Request {
    let target = PaneTarget::NewWindow {
        id: "a".repeat(32).parse().unwrap(),
        session: None,
        inherit_from: None,
    };
    Request::new(
        EPOCH,
        RequestId::new([7; 16]).unwrap(),
        target,
        None,
        Geometry::INITIAL,
    )
}

fn attached(request: &Request) -> Result<Vec<u8>, Error> {
    let (_, data) = frame::read_frame(&mut request.encode()?.as_slice())?;
    let checked = launch::decode(&data, EPOCH)?;
    let tab: WindowView = serde_json::from_value(json!({
        "id":checked.tab,"is_active":true,"focused_block_id":process().block,
        "layout":{"name":"Main","blocks":[process().block],"tree":{"k":"p","i":0}},
    }))?;
    let version = CatalogVersion {
        epoch: EPOCH,
        revision: 9,
    };
    let cursor = Position::new([8; 16], 3);

    let mut bytes = Vec::new();
    launch::acknowledge(
        &mut bytes,
        checked.request_id,
        PlacementReceipt {
            version,
            terminal: TerminalBinding {
                name: checked.pane,
                process: process(),
            },
            destination: tab,
        },
    )?;
    frame::write_frame(&mut bytes, CURSOR, &cursor.encode())?;
    bytes.extend_from_slice(b"terminal bytes");
    Ok(bytes)
}

#[test]
fn only_the_first_catalog_supplies_launch_discovery() -> Result<()> {
    let catalog = |epoch: BootId| {
        serde_json::from_value(json!({
            "protocol": WORKSPACE_PROTOCOL, "epoch": epoch, "revision": 3, "terminals": [], "sessions": [],
            "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
        }))
    };
    let session = CommandSession::default();
    session.observe_catalog(&catalog(EPOCH)?);
    session.observe_catalog(&catalog(OTHER)?);

    let create = request();
    session.launch(&create, |first| {
        assert_eq!(first, create.encode()?);
        Ok((Cursor::new(attached(&create)?), Vec::new()))
    })?;
    Ok(())
}

#[test]
fn a_launch_cannot_move_to_a_replacement_host() -> Result<()> {
    let mut writes = Vec::new();
    let Err(error) = CommandSession::default().launch(&request(), |first| {
        assert_eq!(first, b"", "sent a launch before checking the replacement");
        let reply = super::frame(PROBE, &serde_json::to_vec(&host(OTHER))?);
        Ok((Cursor::new(reply), &mut writes))
    }) else {
        panic!("launched on a replacement host")
    };
    assert!(error.to_string().contains("host restarted"));
    assert!(
        !matches!(error, Error::Unconfirmed(_)),
        "only a probe was sent"
    );
    let mut wire = writes.as_slice();
    assert_eq!(frame::read_frame(&mut wire)?.0, PROBE);
    assert_eq!(wire, b"");
    Ok(())
}

#[test]
fn a_new_catalog_can_launch_on_a_publisher_with_stale_discovery() -> Result<()> {
    let session = CommandSession::default();
    discover(&session, &host(OTHER))?;
    let create = request();
    let (_, _, writes) = session.launch(&create, |first| {
        assert!(first.is_empty(), "a changed epoch needs a fresh probe");
        let mut reply = super::frame(PROBE, &serde_json::to_vec(&host(EPOCH))?);
        reply.extend(attached(&create)?);
        Ok((Cursor::new(reply), Vec::new()))
    })?;
    let mut wire = writes.as_slice();
    assert_eq!(frame::read_frame(&mut wire)?.0, PROBE);
    assert_eq!(wire, create.encode()?);

    let (_, _, writes) = session.launch(&create.resolve(), |first| {
        assert_eq!(first, create.resolve().encode()?);
        Ok((Cursor::new(attached(&create.resolve())?), Vec::new()))
    })?;
    assert_eq!(writes, [] as [u8; 0]);
    Ok(())
}

#[test]
fn a_warm_launch_returns_the_active_stream_after_the_cursor() -> Result<()> {
    let session = CommandSession::default();
    discover(&session, &host(EPOCH))?;
    let create = request();
    let (receipt, mut reader, writes) = session.launch(&create, |first| {
        assert_eq!(first, create.encode()?);
        Ok((Cursor::new(attached(&create)?), Vec::new()))
    })?;
    assert_eq!(receipt.placement.version.revision, 9);
    assert_eq!(receipt.position.0.revision(), 3);
    assert_eq!(writes, b"");

    let mut output = String::new();
    reader.read_to_string(&mut output)?;
    assert_eq!(output, "terminal bytes");
    Ok(())
}

#[test]
fn after_a_lost_reply_the_client_probes_then_only_looks_up_the_original_launch() -> Result<()> {
    let session = CommandSession::default();
    discover(&session, &host(EPOCH))?;
    let create = request();
    let lost = session.launch(&create, |first| {
        assert_eq!(first, create.encode()?);
        Ok((Cursor::new(Vec::new()), Vec::new()))
    });
    let Err(error) = lost else {
        panic!("lost launch response offered a fallback");
    };
    assert!(matches!(error, Error::Unconfirmed(_)), "{error:#}");

    let lookup = create.resolve();
    let (receipt, _, writes) = session.launch(&lookup, |first| {
        assert_eq!(first, b"");
        let mut response = super::frame(PROBE, &serde_json::to_vec(&host(EPOCH))?);
        response.extend(attached(&lookup)?);
        Ok((Cursor::new(response), Vec::new()))
    })?;
    let mut bytes = writes.as_slice();
    assert_eq!(frame::read_frame(&mut bytes)?.0, PROBE);
    let (op, data) = frame::read_frame(&mut bytes)?;
    assert_eq!(op, LAUNCH_ATTACH);
    let request = launch::decode(&data, EPOCH)?;
    assert!(request.create.is_none());
    assert_eq!(request.request_id, RequestId::new([7; 16]).unwrap());
    assert_eq!(receipt.placement.destination.id, request.tab);
    assert_eq!(bytes, b"");
    Ok(())
}

#[test]
fn rejection_preserves_the_reason_and_clears_discovery() -> Result<()> {
    let session = CommandSession::default();
    discover(&session, &host(EPOCH))?;
    let create = request();
    let outcome = session.launch(&create, |_| {
        let mut reply = Vec::new();
        launch::reject(&mut reply, ErrorCode::Rejected, "missing anchor")?;
        Ok((Cursor::new(reply), Vec::new()))
    });
    let Err(error) = outcome else {
        panic!("a refused launch cannot offer a fallback");
    };
    assert!(matches!(&error,Error::Rejected(reason) if reason.code == ErrorCode::Rejected));
    assert_eq!(error.to_string(), "missing anchor");
    session.launch(&create, |first| {
        assert_eq!(first, b"", "kept discovery after a refusal");
        let mut reply = super::frame(PROBE, &serde_json::to_vec(&host(EPOCH))?);
        reply.extend(attached(&create)?);
        Ok((Cursor::new(reply), Vec::new()))
    })?;
    Ok(())
}

#[test]
fn a_cold_lookup_checks_identity_and_protocol_before_writing_the_lookup() -> Result<()> {
    let lookup = request().resolve();
    let mut incompatible = host(EPOCH);
    incompatible.protocol += 1;
    for info in [host(OTHER), incompatible] {
        let session = CommandSession::default();
        let mut writes = Vec::new();
        let result = session.launch(&lookup, |first| {
            assert_eq!(first, b"");
            let response = super::frame(PROBE, &serde_json::to_vec(&info)?);
            Ok((Cursor::new(response), &mut writes))
        });
        assert!(result.is_err(), "an unsafe lookup did not fail");
        drop(result);

        let mut wire = writes.as_slice();
        assert_eq!(frame::read_frame(&mut wire)?.0, PROBE);
        assert_eq!(wire, b"");
    }
    Ok(())
}

#[test]
fn a_discovery_failure_cannot_trigger_a_lookup_but_a_launch_write_failure_can() -> Result<()> {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Failure {
        Probe,
        Launch,
        Flush,
    }

    struct BrokenStream {
        fail: Failure,
        sent: Vec<u8>,
    }

    impl Write for BrokenStream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail == Failure::Launch && bytes.first() == Some(&LAUNCH_ATTACH) {
                return Err(io::Error::other("interrupted launch"));
            }
            self.sent.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            let mut wire = self.sent.as_slice();
            let (op, _) = frame::read_frame(&mut wire).map_err(io::Error::other)?;
            assert_eq!(op, PROBE);
            if matches!(
                (self.fail, wire.is_empty()),
                (Failure::Probe, true) | (Failure::Flush, false)
            ) {
                return Err(io::Error::other("flush interrupted"));
            }
            Ok(())
        }
    }

    for fail in [Failure::Probe, Failure::Launch, Failure::Flush] {
        let session = CommandSession::default();
        discover(&session, &host(OTHER))?;
        let Err(error) = session.launch(&request(), |first| {
            assert_eq!(first, b"");
            let reply = super::frame(PROBE, &serde_json::to_vec(&host(EPOCH))?);
            Ok((
                Cursor::new(reply),
                BrokenStream {
                    fail,
                    sent: Vec::new(),
                },
            ))
        }) else {
            panic!("accepted an interrupted {fail:?}");
        };
        assert!(
            matches!(&error, Error::Workspace(WorkspaceError::Io(_)))
                || matches!(&error,Error::Unconfirmed(cause) if matches!(**cause,Error::Io(_))),
            "{error:#}"
        );
        assert_eq!(
            matches!(error, Error::Unconfirmed(_)),
            fail != Failure::Probe,
            "{fail:?}: {error:#}"
        );
    }
    Ok(())
}
