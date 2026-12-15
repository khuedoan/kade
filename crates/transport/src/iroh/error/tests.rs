use super::Error;
use iroh::endpoint::{ConnectionError, ReadError, WriteError};
use std::io;

#[test]
fn a_source_reset_can_interrupt_the_header_payload_or_relay_reader() {
    let reset = ReadError::Reset(3u32.into());
    for error in [
        Error::Record(reset.clone().into()),
        Error::Read(reset.clone()),
        Error::Io(reset.into()),
    ] {
        assert!(error.download_source_failed(), "{error:?}");
        assert!(!error.canceled(), "{error:?}");
    }
}

#[test]
fn transport_and_local_errors_do_not_imply_a_failed_source() {
    let abort = ReadError::Reset(1u32.into());
    assert!(Error::Read(abort.clone()).canceled());
    let lost = ReadError::ConnectionLost(ConnectionError::Reset);
    for error in [
        Error::Read(abort.clone()),
        Error::Record(abort.clone().into()),
        Error::Io(abort.into()),
        Error::Read(lost.clone()),
        Error::Io(lost.into()),
        Error::Write(WriteError::Stopped(3u32.into())),
        Error::Io(io::Error::other("stream reset by peer: error 3")),
        Error::Incomplete,
    ] {
        assert!(!error.download_source_failed(), "{error:?}");
    }
}
