//! Read one ordered stream of complete snapshots.

use super::Subscription;
use anyhow::Result;
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL};
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, WORKSPACE_CATALOG};
use kade_protocol::{ErrorCode, frame};
use std::io::Cursor;

fn snapshot(revision: u64) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "protocol": WORKSPACE_PROTOCOL, "epoch": "00000000000000000000000000000001", "revision": revision, "terminals": [], "sessions": [], "windows": [],
        "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
    }))
    .unwrap()
}

#[test]
fn repeated_frames_keep_the_original_scope_and_revision_order() -> Result<()> {
    let mut feed = Subscription::open(
        ProtocolPolicy::Exact,
        || false,
        |mut request| {
            assert_eq!(
                frame::read_frame(&mut request)?,
                (CATALOG_SUBSCRIBE, WORKSPACE_CATALOG.to_vec())
            );
            assert_eq!(request, b"");

            let mut data = Vec::new();
            frame::write_frame(&mut data, b'm', &snapshot(1))?;
            let delta = br#"{"base":{"epoch":"00000000000000000000000000000001","revision":1},"revision":2,"focus":null}"#;
            for _ in 0..2 {
                frame::write_frame(&mut data, b'h', &[])?;
                frame::write_frame(&mut data, b'd', delta)?;
            }

            Ok(crate::Stream::new(Cursor::new(data), Vec::new()))
        },
    )?;

    assert_eq!(feed.first.catalog.version.revision, 1);
    assert_eq!(feed.first.windows, Vec::new());
    assert_eq!(feed.updates.snapshot()?.catalog.version.revision, 2);
    assert_eq!(
        feed.updates.snapshot().unwrap_err().to_string(),
        "Catalog order changed"
    );
    Ok(())
}

#[test]
fn a_rejected_or_incomplete_update_cannot_reopen_the_stream() {
    let denied = ErrorCode::Rejected.encode("Denied");

    for (op, body) in [(b'h', &[][..]), (b'e', denied.as_slice()), (b'm', &[])] {
        let mut attempts = 0;
        let result = Subscription::open(
            ProtocolPolicy::Exact,
            || false,
            |_| {
                attempts += 1;
                let mut wire = Vec::new();
                frame::write_frame(&mut wire, op, body)?;
                ErrorCode::UnknownOperation.write(&mut wire, "")?;
                Ok(crate::Stream::new(Cursor::new(wire), Vec::new()))
            },
        );
        let Err(_) = result else {
            panic!("unexpected valid catalog")
        };
        assert_eq!(attempts, 1);
    }
}

#[test]
fn a_heartbeat_checks_for_cancellation_before_reading_another_frame() -> Result<()> {
    use std::cell::Cell;

    let mut data = Vec::new();
    frame::write_frame(&mut data, b'h', &[])?;
    frame::write_frame(&mut data, b'm', &snapshot(1))?;

    let mut feed = super::Catalog::open(Cursor::new(data), &mut Vec::new())?;
    let canceled = Cell::new(false);
    let error = feed.snapshot_until(|| canceled.replace(true)).unwrap_err();
    assert_eq!(error.to_string(), "Catalog subscription canceled");
    assert_eq!(feed.snapshot()?.catalog.version.revision, 1);
    Ok(())
}

#[test]
fn cancellation_stops_a_heartbeat() {
    use std::cell::Cell;

    let connected = Cell::new(false);
    let result = Subscription::open(
        ProtocolPolicy::Exact,
        || connected.get(),
        |_| {
            connected.set(true);
            let mut data = Vec::new();
            frame::write_frame(&mut data, b'h', &[])?;
            Ok(crate::Stream::new(Cursor::new(data), Vec::new()))
        },
    );
    let Err(error) = result else {
        panic!("ignored cancellation")
    };
    assert_eq!(error.to_string(), "Catalog subscription canceled");
}
