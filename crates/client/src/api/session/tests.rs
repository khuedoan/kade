//! Keep the first command, a service refusal and the final reply distinguishable.

use super::{CHECKED_COMMAND, CommandSession};
use crate::Error;
use crate::api::tests::{EPOCH, OTHER, host, process};
use crate::api::{self, Reply, Response, read_reply};
use anyhow::Result;
use kade_protocol::api::block::{BlockEvent, LaunchOptions};
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL};
use kade_protocol::api::framing::{COMMAND, PROBE, accept_checked, read_command};
use kade_protocol::api::request::{ApiRequest, BlockRequest, ServerRequest, TerminalRequest};
use kade_protocol::api::server::{ServerInfo, WaitTarget};
use kade_protocol::{ErrorCode, RequestId, frame};
use std::io::Cursor;
use std::num::NonZeroU128;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn rename() -> ApiRequest {
    ApiRequest::Block(BlockRequest::Rename {
        terminal: process(),
        label: Some("Review".into()),
    })
}

fn frame(op: u8, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    frame::write_frame(&mut bytes, op, data).unwrap();
    bytes
}

fn discovery() -> Vec<u8> {
    frame(PROBE, &WORKSPACE_PROTOCOL.to_be_bytes())
}

fn discover(session: &CommandSession, info: &ServerInfo) -> Result<()> {
    let (_, writes, _) = session.request(
        |first| {
            assert_eq!(
                first,
                discovery(),
                "service admission must include the probe"
            );
            Ok((
                Cursor::new(frame(PROBE, &serde_json::to_vec(info)?)),
                Vec::new(),
            ))
        },
        &rename(),
        Some(info.epoch),
        ProtocolPolicy::Exact,
    )?;
    let mut bytes = writes.as_slice();
    assert_eq!(frame::read_frame(&mut bytes)?.0, COMMAND);
    assert_eq!(bytes, b"");
    Ok(())
}

fn checked(mut first: &[u8]) -> Result<Vec<u8>, Error> {
    let (op, data) = frame::read_frame(&mut first)?;
    assert_eq!(op, CHECKED_COMMAND);
    assert_eq!(first, b"");
    Ok(data)
}

#[test]
fn a_warm_edit_needs_one_open_and_still_requires_the_normal_reply() -> Result<()> {
    let session = CommandSession::default();
    let info = host(EPOCH);
    discover(&session, &info)?;

    for complete in [true, false] {
        let mut opens = 0;
        let (mut reply, writes, _) = session.request(
            |first| {
                opens += 1;
                let mut reply = Vec::new();
                let request = accept_checked(&mut reply, &checked(first)?, info.epoch)?;
                assert_eq!(
                    serde_json::to_value(request)?,
                    serde_json::to_value(rename())?
                );
                if complete {
                    frame::write_frame(&mut reply, b'x', &[])?;
                }
                Ok((Cursor::new(reply), Vec::new()))
            },
            &rename(),
            Some(EPOCH),
            ProtocolPolicy::Exact,
        )?;
        assert!(writes.is_empty(), "extra writes after admission");
        let result = read_reply(&mut reply, &rename());
        if complete {
            assert_eq!(result?, Reply::Finished(None));
        } else {
            result.expect_err("admission alone cannot confirm the edit");
        }
        assert_eq!(opens, 1);
    }

    Ok(())
}

#[test]
fn the_host_checks_the_epoch_and_protocol_before_dispatch() -> Result<()> {
    let session = CommandSession::default();
    let info = host(EPOCH);
    discover(&session, &info)?;
    let mut request = Vec::new();
    session.request(
        |first| {
            request = checked(first)?;
            Ok((Cursor::new(frame(CHECKED_COMMAND, &[])), Vec::new()))
        },
        &rename(),
        None,
        ProtocolPolicy::Exact,
    )?;

    let mut incompatible: serde_json::Value = serde_json::from_slice(&request)?;
    incompatible["protocol"] = (WORKSPACE_PROTOCOL + 1).into();
    let incompatible = serde_json::to_vec(&incompatible)?;

    for (request, epoch) in [(&request, OTHER), (&incompatible, EPOCH)] {
        let mut reply = Vec::new();
        assert!(accept_checked(&mut reply, request, epoch).is_err());
        assert!(reply.is_empty(), "acknowledged invalid preconditions");
    }

    Ok(())
}

#[test]
fn uncertain_writes_and_rejections_invalidate_discovery_without_retry() -> Result<()> {
    let session = CommandSession::default();
    let info = host(EPOCH);
    for failure in [
        None,
        Some(vec![]),
        Some(frame(b'e', &ErrorCode::Rejected.encode("stale"))),
        Some(frame(b'x', &[])),
    ] {
        discover(&session, &info)?;
        let mut opens = 0;
        let result = session.request(
            |first| {
                opens += 1;
                checked(first)?;
                let Some(reply) = &failure else {
                    return Err(Error::Denied);
                };
                Ok((Cursor::new(reply), Vec::new()))
            },
            &rename(),
            None,
            ProtocolPolicy::Exact,
        );
        result.expect_err("failed admission must not send another command");
        assert_eq!(opens, 1);
    }
    Ok(())
}

#[test]
fn a_blocked_request_and_its_late_failure_leave_new_discovery_alone() -> Result<()> {
    let session = CommandSession::default();
    discover(&session, &host(EPOCH))?;
    let (started, ready) = mpsc::channel();
    let (finish, blocked) = mpsc::channel();
    let timeout = Duration::from_secs(3);
    let next = host(OTHER);

    thread::scope(|scope| -> Result<()> {
        let shared = &session;
        let slow = scope.spawn(move || {
            shared.request(
                |first| {
                    checked(first)?;
                    started.send(()).unwrap();
                    blocked.recv_timeout(timeout).unwrap();
                    Ok((Cursor::new(Vec::new()), Vec::new()))
                },
                &rename(),
                None,
                ProtocolPolicy::Exact,
            )
        });
        ready.recv_timeout(timeout)?;
        discover(&session, &next)?;
        finish.send(())?;
        slow.join()
            .unwrap()
            .expect_err("the held response was lost");
        Ok(())
    })?;

    session.request(
        |first| {
            let mut reply = Vec::new();
            accept_checked(&mut reply, &checked(first)?, next.epoch)?;
            Ok((Cursor::new(reply), Vec::new()))
        },
        &rename(),
        None,
        ProtocolPolicy::Exact,
    )?;
    Ok(())
}
