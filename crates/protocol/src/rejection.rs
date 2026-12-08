//! A stable code describes the failure. Text is for display only.

use crate::frame;
use std::io::{self, Write};
use std::str;
use strum::FromRepr;
use thiserror::Error;

/// The first byte of a workspace or terminal rejection.
#[derive(Clone, Copy, Debug, Error, FromRepr, Eq, PartialEq)]
#[repr(u8)]
pub enum ErrorCode {
    /// The operation failed without a more specific recovery rule.
    #[error("Request rejected")]
    Rejected = 1,
    /// The peer could not decode or validate the request.
    #[error("Invalid request")]
    InvalidRequest = 2,
    /// A wait reached its deadline before the target completed.
    #[error("Wait timed out")]
    WaitTimeout = 3,
    /// The requested terminal is absent.
    #[error("Unknown terminal")]
    UnknownTerminal = 4,
    /// The workspace or terminal does not support the requested operation.
    #[error("Unknown terminal operation")]
    UnknownOperation = 5,
    /// The viewer can no longer use this stream.
    #[error("Terminal attachment closed")]
    AttachmentClosed = 6,
    /// The process no longer matches the requested identity.
    #[error("Terminal process changed")]
    Replaced = 7,
    /// The server no longer matches the run that admitted the request.
    #[error("The host restarted. Check the change.")]
    Restarted = 8,
}

impl ErrorCode {
    /// Encode one bounded diagnostic. Keep the code and complete UTF-8 characters.
    #[must_use]
    pub fn encode(self, message: &str) -> Vec<u8> {
        let end = message.floor_char_boundary(frame::FRAME_LIMIT - 1);
        let mut bytes = Vec::with_capacity(end + 1);
        bytes.push(self as u8);
        bytes.extend_from_slice(&message.as_bytes()[..end]);
        bytes
    }

    /// Send a workspace or terminal error in a single frame.
    ///
    /// # Errors
    /// Return the transport write error.
    pub fn write(self, writer: &mut dyn Write, message: &str) -> io::Result<()> {
        frame::write_frame(writer, b'e', &self.encode(message))
    }
}

/// A rejection came from a peer. Never use its message to decide what to do.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{message}")]
pub struct Rejection {
    /// Failure reported by the sender.
    pub code: ErrorCode,
    message: String,
}

/// The payload does not contain a known code followed by bounded UTF-8.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("Invalid rejection frame")]
pub struct InvalidRejection;

impl Rejection {
    /// Decode an error payload, including a negative launch receipt.
    ///
    /// # Errors
    /// Reject empty, oversized, unknown and malformed records.
    pub fn decode(bytes: &[u8]) -> Result<Self, InvalidRejection> {
        let [tag, message @ ..] = bytes else {
            return Err(InvalidRejection);
        };
        if bytes.len() > frame::FRAME_LIMIT {
            return Err(InvalidRejection);
        }
        let code = ErrorCode::from_repr(*tag).ok_or(InvalidRejection)?;
        let message = str::from_utf8(message).map_err(|_| InvalidRejection)?;
        Ok(Self {
            code,
            message: if message.is_empty() {
                code.to_string()
            } else {
                message.to_owned()
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_codes_do_not_depend_on_display_text() {
        for (byte, code) in [
            (1, ErrorCode::Rejected),
            (2, ErrorCode::InvalidRequest),
            (3, ErrorCode::WaitTimeout),
            (4, ErrorCode::UnknownTerminal),
            (5, ErrorCode::UnknownOperation),
            (6, ErrorCode::AttachmentClosed),
            (7, ErrorCode::Replaced),
            (8, ErrorCode::Restarted),
        ] {
            let encoded = code.encode("changed text");
            assert_eq!(encoded[0], byte);
            let failure = Rejection::decode(&encoded).unwrap();
            assert_eq!(failure.code, code);
            assert_eq!(failure.to_string(), "changed text");
            assert_eq!(
                Rejection::decode(&[byte]).unwrap().to_string(),
                code.to_string()
            );
        }
    }

    #[test]
    fn a_malformed_payload_cannot_prove_rejection() {
        for bytes in [
            &[][..],
            b"Wait timed out",
            &[0],
            &[255],
            &[1, 255],
            &vec![1; frame::FRAME_LIMIT + 1],
        ] {
            assert_eq!(Rejection::decode(bytes), Err(InvalidRejection));
        }
    }

    #[test]
    fn truncate_only_at_complete_character_boundaries() -> io::Result<()> {
        let mut wire = Vec::new();
        let prefix = "a".repeat(frame::FRAME_LIMIT - 2);
        ErrorCode::Rejected.write(&mut wire, &format!("{prefix}界"))?;
        let mut reader = wire.as_slice();
        let (tag, data) = frame::read_frame(&mut reader)?;
        assert_eq!(tag, b'e');
        assert_eq!(Rejection::decode(&data).unwrap().to_string(), prefix);
        assert_eq!(reader, b"");
        Ok(())
    }
}
