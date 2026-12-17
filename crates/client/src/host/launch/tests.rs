//! Exercise the production launch decision without opening a network connection.

use super::Registration;
use crate::{Error, Result, Stream};
use kade_protocol::api::block::{PaneTarget, TerminalBinding};
use kade_protocol::api::catalog::{CatalogVersion, PlacementReceipt};
use kade_protocol::api::framing::launch;
use kade_protocol::terminal::{Geometry, Position};
use kade_protocol::{BootId, ErrorCode, RequestId, WindowId, terminal};
use serde_json::json;
use std::io;
use std::num::NonZeroU128;
use std::sync::atomic::{AtomicBool, Ordering};

const TAB: WindowId = WindowId(NonZeroU128::MIN);
const POSITION: Position = Position::new([19; 16], 27);

fn request() -> launch::Request {
    let target = PaneTarget::NewWindow {
        id: TAB,
        session: None,
        inherit_from: None,
    };
    launch::Request::new(
        BootId(NonZeroU128::MIN),
        RequestId::new([6; 16]).unwrap(),
        target,
        None,
        Geometry::INITIAL,
    )
}

fn reply() -> Result<(launch::Receipt, Stream)> {
    let receipt = launch::Receipt {
        placement: PlacementReceipt {
            terminal: TerminalBinding {
                name: format!("shell-{TAB}"),
                process: terminal::Address::decode(&[1; 48])?,
            },
            destination: serde_json::from_value(json!({
                "id": TAB,"is_active":true,"focused_block_id":terminal::Address::decode(&[1;48])?.block,
                "layout": {"name": "Main", "blocks": [terminal::Address::decode(&[1;48])?.block], "tree": {"k": "p", "i": 0}}
            }))?,
            version: CatalogVersion {
                epoch: BootId(NonZeroU128::MIN),
                revision: 11,
            },
        },
        position: POSITION,
    };
    let link = Stream {
        read: Box::new(io::empty()),
        write: Box::new(io::sink()),
    };
    Ok((receipt, link))
}

#[test]
fn a_lost_reply_can_only_resolve_the_same_origin_and_cursor() -> Result<()> {
    for lost in [false, true] {
        let request = request();
        let mut calls = 0;
        let saved = super::launch(
            &request,
            || true,
            |next| {
                calls += 1;
                match calls {
                    1 => {
                        assert_eq!(next.encode()?, request.encode()?);
                        if lost {
                            return Err(Error::unconfirmed(io::Error::other("lost receipt")));
                        }
                    }
                    2 if lost => assert_eq!(next.encode()?, request.resolve().encode()?),
                    _ => panic!("repeated a launch"),
                }
                reply()
            },
        )?;

        assert_eq!(calls, if lost { 2 } else { 1 });
        assert_eq!(saved.placement.destination.id, TAB);
        assert_eq!(saved.placement.version.revision, 11);

        let ((false, Registration::Started(stream)) | (true, Registration::Recovered(stream))) =
            (lost, saved.stream)
        else {
            panic!("wrong input policy for the attachment");
        };
        assert!(
            matches!(stream.pending, terminal::PendingAttachment { first: (terminal::CURSOR, bytes), .. } if bytes == POSITION.encode())
        );
    }

    Ok(())
}

#[test]
fn an_unconfirmed_launch_is_looked_up_once_and_a_refusal_never() -> Result<()> {
    let request = request();
    let live = AtomicBool::new(true);
    let mut calls = 0;
    let lost = super::launch(
        &request,
        || live.load(Ordering::Acquire),
        |next| {
            calls += 1;
            match calls {
                1 => Err(Error::unconfirmed(io::Error::other("no reply"))),
                2 if next.is_resolution() => Err(io::Error::other("not running").into()),
                _ => panic!("launched a second shell"),
            }
        },
    );
    assert!(lost.is_err(), "a failed lookup cannot start a shell");
    assert_eq!(calls, 2);

    let mut bytes = Vec::new();
    launch::reject(&mut bytes, ErrorCode::Rejected, "invalid anchor")?;
    let rejected = super::launch(
        &request,
        || live.load(Ordering::Acquire),
        |next| {
            assert!(!next.is_resolution(), "retried an explicit rejection");
            next.receive(&mut bytes.as_slice())?;
            panic!("accepted a rejected launch")
        },
    );
    assert_eq!(
        rejected.err().expect("refusal").to_string(),
        "invalid anchor"
    );
    Ok(())
}

#[test]
fn a_closed_pane_cannot_recover_an_unconfirmed_launch() {
    let live = AtomicBool::new(true);
    let result = super::launch(
        &request(),
        || live.load(Ordering::Acquire),
        |next| {
            assert!(!next.is_resolution(), "looked up a closed pane");
            live.store(false, Ordering::Release);
            Err(Error::unconfirmed(io::Error::other("lost reply")))
        },
    );
    assert!(result.is_err());
}

#[test]
fn a_failed_connection_does_not_start_a_second_connection() {
    let mut attempts = 0;
    let result = super::launch(
        &request(),
        || true,
        |_| {
            attempts += 1;
            Err(io::Error::other("could not connect").into())
        },
    );
    assert_eq!(attempts, 1, "looked up a launch that could not be sent");
    assert_eq!(
        result.err().expect("connection failure").to_string(),
        "could not connect"
    );
}
