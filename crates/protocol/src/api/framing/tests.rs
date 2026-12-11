use super::MAX_SEND_BYTES;
use crate::ProcessRef;
use crate::api::block::BlockEvent;
use crate::api::request::BlockRequest;

use crate::api::discovery::WORKSPACE_PROTOCOL;
use crate::api::error::WorkspaceError;
use crate::api::framing::{CHECKED_COMMAND, COMMAND, accept_checked};
use crate::api::request::ApiRequest;
use crate::api::server::{HostBuild, ServerInfo};
use crate::frame::{self, FRAME_LIMIT};
use crate::terminal::Address;
use anyhow::Result;
use kade_session::BootId;
use std::num::NonZeroU128;

/// The epoch is the boot ID of the process in every launch receipt.
pub(super) const EPOCH: BootId =
    BootId(NonZeroU128::new(0x0101_0101_0101_0101_0101_0101_0101_0101).unwrap());

pub(super) const OTHER: BootId = BootId(NonZeroU128::MIN);

pub(super) fn process() -> ProcessRef {
    Address::decode(&[1; 48]).unwrap()
}

#[test]
fn discovery_reports_a_different_protocol_before_reading_other_fields() -> Result<()> {
    let mut wire = Vec::new();
    frame::write_frame(&mut wire, super::PROBE, br#"{"protocol":1,"epoch":7}"#)?;
    let error = super::read_probe(&mut wire.as_slice()).unwrap_err();
    assert!(matches!(error, WorkspaceError::Incompatible(1)));
    Ok(())
}

#[test]
fn ordinary_commands_require_an_object_in_both_frames() -> Result<()> {
    let checked = |command| {
        format!(r#"{{"protocol":{WORKSPACE_PROTOCOL},"epoch":"{EPOCH}","command":{command}}}"#)
    };
    for input in [
        "[1]",
        r#"["server.status"]"#,
        r#"["session.create","11111111111111111111111111111111","PRIVATE",[]]"#,
        r#""server.status""#,
        "null",
    ] {
        assert!(serde_json::from_str::<ApiRequest>(input).is_err());
        let mut ack = Vec::new();
        for result in [
            super::read_command(&mut &[][..], input.as_bytes().to_vec()),
            accept_checked(&mut ack, checked(input).as_bytes(), EPOCH),
        ] {
            let Err(WorkspaceError::Command(error)) = result else {
                panic!("expected an invalid command object");
            };
            assert_eq!(
                error.to_string(),
                "[bad_request] Expected a JSON object with an `op` field"
            );
        }
        assert_eq!(ack, b"");
    }

    let input = r#"  { "op": "server.status" }  "#;
    let mut ack = Vec::new();
    assert_eq!(
        super::read_command(&mut &[][..], input.as_bytes().to_vec())?.method(),
        "server.status"
    );
    assert_eq!(
        accept_checked(&mut ack, checked(input).as_bytes(), EPOCH)?.method(),
        "server.status"
    );
    assert_eq!(
        frame::read_frame(&mut ack.as_slice())?,
        (CHECKED_COMMAND, Vec::new())
    );
    Ok(())
}

#[test]
fn misspelled_launch_fields_cannot_start_a_default_shell() {
    use serde_json::json;

    let request = json!({"op":"terminal.run", "request_id": EPOCH, "wait": false});
    let decode = |json| super::read_command(&mut &[][..], serde_json::to_vec(&json).unwrap());
    decode(request.clone()).unwrap();
    for (key, value) in [
        ("args", json!(["make"])),
        ("focus", json!(true)),
        ("options", json!({"keep": true})),
    ] {
        let mut invalid = request.clone();
        invalid[key] = value;
        assert!(decode(invalid).is_err(), "{key}");
    }
}

#[test]
fn terminal_input_must_be_utf8() {
    let mut json = serde_json::to_vec(&ApiRequest::Block(BlockRequest::Event {
        process: process(),
        event: BlockEvent::Text("invalid".into()),
    }))
    .unwrap();
    let offset = json.windows(7).position(|part| part == b"invalid").unwrap();
    json[offset] = 0xf0;
    assert!(super::read_command(&mut &[][..], json).is_err());
}

#[test]
fn large_sends_handle_escapes_and_split_utf8_without_partial_input() -> Result<()> {
    for text in [
        "\"".repeat(FRAME_LIMIT / 2),
        format!("{}{}", "a".repeat(FRAME_LIMIT - 1), "é".repeat(24576)),
    ] {
        let mut wire = Vec::new();
        let command = ApiRequest::Block(BlockRequest::Event {
            process: process(),
            event: BlockEvent::Text(text.clone()),
        });
        super::write_command(&mut wire, &command)?;

        let mut data = wire.as_slice();
        assert_eq!(frame::read_frame(&mut data)?, (COMMAND, Vec::new()));
        assert!(super::read_command(&mut &data[..data.len() - 1], Vec::new()).is_err());
        let ApiRequest::Block(BlockRequest::Event {
            event: BlockEvent::Text(decoded),
            ..
        }) = super::read_command(&mut data, Vec::new())?
        else {
            panic!("expected send");
        };
        assert_eq!(decoded, text);
        assert_eq!(data, b"");
    }

    let mut wire = Vec::new();
    let command = ApiRequest::Block(BlockRequest::Event {
        process: process(),
        event: BlockEvent::Text("a".repeat(MAX_SEND_BYTES + 1)),
    });
    let host = ServerInfo {
        protocol: WORKSPACE_PROTOCOL,
        epoch: EPOCH,
        host_name: None,
        host_build: HostBuild {
            version: "test".into(),
            source: None,
        },
    };
    assert!(matches!(
        super::encode_checked(&host, &command),
        Err(WorkspaceError::InputLimit)
    ));
    assert!(matches!(
        super::write_command(&mut wire, &command),
        Err(WorkspaceError::InputLimit)
    ));
    assert_eq!(wire, b"");
    frame::write_message(&mut wire, COMMAND, &serde_json::to_vec(&command)?)?;
    let mut data = wire.as_slice();
    let (_, first) = frame::read_frame(&mut data)?;
    assert!(super::read_command(&mut data, first).is_err());
    Ok(())
}
