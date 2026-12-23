//! Count real workspace requests.

use super::{Event, Peer, command};
use crate::session::{NEXT_BOOT, TEST_BOOT, scene_process};
use anyhow::Result;
use kade_client::block::label::PaneLabel;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::{BootId, ErrorCode, frame};
use serde_json::{Value, json};
use std::io::Read as _;
use std::os::unix::net::UnixStream;

fn rename(epoch: BootId) -> Result<Peer> {
    let current = CatalogVersion { epoch, revision: 1 };
    let edit = PaneLabel::new(None)
        .propose(scene_process("main"), Some("Review".into()), &current)
        .expect("first edit");
    Peer::start(|host, tx| super::rename_pane(host, crate::test_pane(7), edit, tx))
}

fn start() -> Result<(Peer, UnixStream)> {
    let peer = rename(TEST_BOOT)?;
    let mut stream = peer.discover()?;
    assert_eq!(
        command(&mut stream)?,
        json!({"op":"block.rename", "terminal":scene_process("main"), "label":"Review"})
    );
    Ok((peer, stream))
}

#[test]
fn a_versioned_rename_needs_no_other_request() -> Result<()> {
    let (peer, mut stream) = start()?;
    frame::write_frame(
        &mut stream,
        b't',
        br#"{"epoch":"00000000000000000000000000000001","revision":9}"#,
    )?;
    frame::write_frame(&mut stream, b'x', &[])?;

    let Event::PaneRenamed(pane, request, result) = peer.event()? else {
        panic!("missing rename receipt");
    };
    assert_eq!(pane, crate::test_pane(7));
    let saved = result?;
    assert_eq!(saved.revision, 9);
    assert_eq!(request.label(), Some("Review"));
    peer.assert_idle();
    Ok(())
}

#[test]
fn refusal_and_lost_completion_surface_the_error_without_resending() -> Result<()> {
    for refused in [true, false] {
        let (peer, mut stream) = start()?;
        if refused {
            ErrorCode::Rejected.write(&mut stream, "Storage full")?;
        } else {
            frame::write_frame(
                &mut stream,
                b't',
                br#"{"epoch":"00000000000000000000000000000001","revision":9}"#,
            )?;
        }
        drop(stream);

        let Event::PaneRenamed(pane, request, Err(error)) = peer.event()? else {
            panic!("rename was not confirmed");
        };
        assert_eq!(pane, crate::test_pane(7));
        assert_eq!(request.process(), scene_process("main"));
        if refused {
            assert_eq!(error.to_string(), "Storage full");
        }
        peer.assert_idle();
    }
    Ok(())
}

#[test]
fn a_queued_edit_never_reaches_a_different_or_unverified_host() -> Result<()> {
    let restarted = json!({
        "protocol": WORKSPACE_PROTOCOL, "epoch": TEST_BOOT, "host_build": {"version": "1.0"},
    });
    for (info, reason) in [
        (restarted, "host restarted"),
        (Value::Null, "Invalid workspace protocol reply"),
    ] {
        let peer = rename(NEXT_BOOT)?;
        let mut stream = peer.answer_probe(&info)?;

        let Event::PaneRenamed(pane, _, Err(error)) = peer.event()? else {
            panic!("missing refusal to send a queued edit");
        };
        assert_eq!(pane, crate::test_pane(7));
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(stream.read(&mut [0])?, 0, "wrote after discovery");
        peer.assert_idle();
    }
    Ok(())
}

#[test]
fn a_receipt_from_another_run_cannot_confirm_a_rename() -> Result<()> {
    let (peer, mut stream) = start()?;
    frame::write_frame(
        &mut stream,
        b't',
        br#"{"epoch":"00000000000000000000000000000002","revision":9}"#,
    )?;
    frame::write_frame(&mut stream, b'x', b"")?;
    drop(stream);
    assert!(matches!(peer.event()?, Event::PaneRenamed(_, _, Err(_))));
    peer.assert_idle();
    Ok(())
}
