use super::Reply;
use anyhow::Result;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::MAX_RESPONSE_BYTES;
use kade_protocol::api::request::{ApiRequest, ServerRequest, WindowRequest};
use kade_protocol::api::server::{HostBuild, ServerInfo};
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_protocol::terminal::Address;
use kade_protocol::{BootId, ProcessRef};
use std::num::NonZeroU128;

/// The epoch is the boot ID of the process in every launch receipt.
pub(super) const EPOCH: BootId =
    BootId(NonZeroU128::new(0x0101_0101_0101_0101_0101_0101_0101_0101).unwrap());

pub(super) const OTHER: BootId = BootId(NonZeroU128::MIN);

pub(super) fn process() -> ProcessRef {
    Address::decode(&[1; 48]).unwrap()
}

pub(super) fn host(epoch: BootId) -> ServerInfo {
    ServerInfo {
        protocol: WORKSPACE_PROTOCOL,
        epoch,
        host_name: None,
        host_build: HostBuild {
            version: "test".into(),
            source: None,
        },
    }
}

#[test]
fn replies_are_complete_before_delivery_and_keep_the_exit_code() -> Result<()> {
    let command = ApiRequest::Window(WindowRequest::Move {
        selection: vec![super::window_id()],
        before: None,
    });

    let record = serde_json::to_vec(&"λ".repeat(FRAME_LIMIT))?;
    let mut wire = Vec::new();
    frame::write_frame(&mut wire, b'h', &[])?;
    frame::write_message(&mut wire, b'm', &record)?;
    super::read_reply(&mut &wire[..wire.len() - 1], &command).unwrap_err();

    frame::write_frame(&mut wire, b'x', &(-1_i32).to_be_bytes())?;
    let mut reader = wire.as_slice();
    assert_eq!(
        super::read_reply(&mut reader, &command)?,
        Reply::Record(b'm', record)
    );
    assert_eq!(
        super::read_reply(&mut reader, &command)?,
        Reply::Finished(Some(-1))
    );
    assert_eq!(reader, b"");

    let response = super::request(&mut wire.as_slice(), &mut Vec::new(), &command)?;
    assert_eq!(response.records, ["λ".repeat(FRAME_LIMIT)]);
    assert_eq!(response.code, -1);
    Ok(())
}

#[test]
fn reject_excess_buffered_output() -> Result<()> {
    let mut wire = Vec::new();
    let bytes = vec![7; FRAME_LIMIT];
    for _ in 0..MAX_RESPONSE_BYTES / FRAME_LIMIT {
        frame::write_frame(&mut wire, b'o', &bytes)?;
    }
    frame::write_frame(&mut wire, b'o', b"!")?;
    frame::write_frame(&mut wire, b'x', &[])?;

    let error = super::request(
        &mut wire.as_slice(),
        &mut Vec::new(),
        &ApiRequest::Server(ServerRequest::Info),
    )
    .unwrap_err();
    assert!(error.to_string().contains("too large"));
    Ok(())
}
