use super::{
    Event, Peer, UndoRequest, close, close_engine, close_group, command, confirm_close,
    execute_undo, finish_edit, pane_workspace, tab,
};
use crate::session::{NEXT_BOOT, TEST_BOOT};
use anyhow::Result;
use kade_client::Error;
use kade_client::api::close_id;
use kade_protocol::frame;
use serde_json::json;
use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn lost_close_and_undo_replies_keep_the_original_requests() -> Result<()> {
    let id = "a".repeat(32).parse().expect("valid test ID");
    let mut view = pane_workspace(id, TEST_BOOT, &["shell"])?;
    let peer = Peer::start(|host, tx| close(host, TEST_BOOT, "window.close", tx, &mut view))?;
    let original = command(&mut peer.discover()?)?;
    let mut retry = peer.discover()?;
    assert_eq!(command(&mut retry)?, original);
    confirm_close(&mut retry, &original)?;
    let undo = Arc::new(UndoRequest {
        epoch: TEST_BOOT,
        target: peer.close_event()?.target,
    });
    peer.assert_idle();

    let peer = Peer::start(|host, tx| execute_undo(host, Arc::clone(&undo), tx))?;
    let original = command(&mut peer.discover()?)?;
    let mut retry = peer.discover()?;
    assert_eq!(command(&mut retry)?, original);
    let mut layout = tab();
    layout.blocks[0] = super::super::scene_process("first").block;
    let receipt = json!({
        "version": {"epoch": TEST_BOOT, "revision": 3},
        "windows": [{"id": id, "layout": layout, "focused_block_id": layout.blocks[0], "is_active": true}],
    });
    frame::write_message(&mut retry, b't', &serde_json::to_vec(&receipt)?)?;
    frame::write_frame(&mut retry, b'x', &[])?;
    let Event::UndoFinished(reply, result) = peer.event()? else {
        panic!("missing Undo confirmation");
    };
    assert!(Arc::ptr_eq(&undo, &reply));
    assert_eq!(result?.version.revision, 3);
    peer.assert_idle();
    Ok(())
}

#[test]
fn a_close_retry_cannot_cross_a_restart() -> Result<()> {
    let id = "a".repeat(32).parse().expect("valid test ID");
    for op in ["window.close_blocks", "session.close"] {
        let mut view = pane_workspace(id, TEST_BOOT, &["shell"])?;
        let peer = Peer::start(|host, tx| close(host, TEST_BOOT, op, tx, &mut view))?;
        command(&mut peer.discover()?)?;
        let mut fresh = peer.discover_in(NEXT_BOOT)?;
        assert_eq!(fresh.read(&mut [0])?, 0);
        if op == "session.close" {
            assert!(peer.close_event().is_err());
        } else {
            assert!(finish_edit(&mut view, &peer)?.result.is_err());
        }
        peer.assert_idle();
    }
    Ok(())
}

#[test]
fn lost_session_close_and_undo_replies_keep_the_original_requests() -> Result<()> {
    let id = "a".repeat(32).parse().expect("valid test ID");
    let request = close_engine(TEST_BOOT).close_session(id, None).unwrap();
    let peer = Peer::start(|host, tx| close_group(host, request, tx))?;
    let original = command(&mut peer.discover()?)?;
    let mut retry = peer.discover()?;
    assert_eq!(command(&mut retry)?, original);
    confirm_close(&mut retry, &original)?;
    let undo = Arc::new(UndoRequest {
        epoch: TEST_BOOT,
        target: peer.close_event()?.target,
    });
    peer.assert_idle();

    let peer = Peer::start(|host, tx| execute_undo(host, Arc::clone(&undo), tx))?;
    let restore = command(&mut peer.discover()?)?;
    assert_eq!(
        restore["target"]["session"],
        json!({
            "id": id, "close": original["close"], "at": original["at"],
        })
    );
    let mut retry = peer.discover()?;
    assert_eq!(command(&mut retry)?, restore);
    let receipt = json!({"version":{"epoch":TEST_BOOT,"revision":3},"windows":[]});
    frame::write_message(&mut retry, b't', &serde_json::to_vec(&receipt)?)?;
    frame::write_frame(&mut retry, b'x', &[])?;
    let Event::UndoFinished(reply, result) = peer.event()? else {
        panic!("missing session Undo confirmation");
    };
    assert!(Arc::ptr_eq(&undo, &reply));
    assert_eq!(result?.version.revision, 3);
    peer.assert_idle();
    Ok(())
}

#[test]
fn a_close_confirmation_keeps_its_request_deadline() -> Result<()> {
    let id = "a".repeat(32).parse().expect("valid test ID");
    let request = close_engine(TEST_BOOT).close_session(id, None).unwrap();
    let peer = Peer::start(|host, tx| close_group(host, request, tx))?;
    let mut stream = peer.discover()?;
    let original = command(&mut stream)?;
    let limit = Instant::now() + Duration::from_millis(100);
    thread::sleep(limit.saturating_duration_since(Instant::now()));
    let receipt = json!({
        "close": original["close"],
        "version": {"epoch": TEST_BOOT, "revision": 2},
        "undo_before_ms": 100,
    });
    frame::write_message(&mut stream, b't', &serde_json::to_vec(&receipt)?)?;
    frame::write_frame(&mut stream, b'x', &[])?;
    let confirmed = peer.close_event()?;
    assert!(confirmed.expires.expect("live at the host's sample") <= limit);
    peer.assert_idle();
    Ok(())
}

#[test]
fn a_close_requires_a_receipt_for_the_exact_operation() -> Result<()> {
    let id = "a".repeat(32).parse().expect("valid test ID");
    for fault in [
        "missing",
        "wrong close",
        "wrong epoch",
        "stale revision",
        "duplicate",
    ] {
        let request = close_engine(TEST_BOOT).close_session(id, None).unwrap();
        let peer = Peer::start(|host, tx| close_group(host, request, tx))?;
        let mut stream = peer.discover()?;
        let original = command(&mut stream)?;
        let mut receipt = json!({
            "close": original["close"],
            "version": {"epoch": TEST_BOOT, "revision": 2},
            "undo_before_ms": 60_000,
        });
        match fault {
            "wrong close" => receipt["close"] = json!(close_id()),
            "wrong epoch" => receipt["version"]["epoch"] = json!(NEXT_BOOT),
            "stale revision" => receipt["version"]["revision"] = json!(1),
            _ => (),
        }
        let times = match fault {
            "missing" => 0,
            "duplicate" => 2,
            _ => 1,
        };
        let record = serde_json::to_vec(&receipt)?;
        let mut reply = Vec::new();
        for _ in 0..times {
            frame::write_message(&mut reply, b't', &record)?;
        }
        frame::write_frame(&mut reply, b'x', &[])?;
        stream.write_all(&reply)?;

        let Event::Close(run, Err(error)) = peer.event()? else {
            panic!("expected a refusal for {fault} receipt");
        };
        assert_eq!(run, TEST_BOOT);
        assert!(
            matches!(
                (fault, &error),
                ("missing" | "duplicate", Error::RecordCount)
                    | ("wrong epoch", Error::ReceiptRun)
                    | (
                        "wrong close" | "stale revision",
                        Error::ReceiptTarget("close")
                    )
            ),
            "{fault} receipt gave {error}"
        );
        peer.assert_idle();
    }
    Ok(())
}
