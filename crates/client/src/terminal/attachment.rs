//! Opening a terminal consumes its pending handshake before the writer is available.
use crate::Stream;
use crate::terminal::Replica;
use kade_protocol::terminal::{Address, Event, PendingAttachment, TerminalError};
use kade_protocol::{ErrorCode, Rejection, frame};
use std::io::{self, Read};

/// The transport and the initial records for the same process.
pub struct Attachment {
    /// Incoming records and the input writer.
    pub link: Stream,
    /// The server binding and the first record for this viewer.
    pub pending: PendingAttachment,
}

/// A stream with a validated opening.
pub struct TerminalStream<'a> {
    pub(super) replica: Replica<'a>,
}

impl<'a> Replica<'a> {
    /// Validate the cursor against this viewer's saved position.
    ///
    /// # Errors
    /// Rejects a corrupt opening or a resume that cannot use the current screen.
    pub fn attach(
        mut self,
        pending: PendingAttachment,
    ) -> Result<(Event, TerminalStream<'a>), TerminalError> {
        if let Some(process) = self.process {
            Address::Bound(process).check(pending.process)?;
        }
        self.process = Some(pending.process);
        let (op, data) = pending.first;
        Ok((self.open(op, data)?, TerminalStream { replica: self }))
    }
}

impl<'a> TerminalStream<'a> {
    /// Retire this connection and keep the last replay position for a reconnect.
    #[must_use]
    pub fn detach(self) -> Replica<'a> {
        self.replica
    }

    /// Decode a record only after the attachment has been accepted.
    ///
    /// # Errors
    /// Rejects another handshake, a malformed record or an invalid replay order.
    pub fn receive(&mut self, op: u8, bytes: Vec<u8>) -> Result<Option<Event>, TerminalError> {
        self.replica.receive(op, bytes)
    }

    /// Read one frame from the attached terminal.
    ///
    /// # Errors
    /// Propagates malformed frames and transport failures.
    pub fn read(reader: &mut dyn Read) -> io::Result<(u8, Vec<u8>)> {
        let (op, data) = frame::read_frame(reader)?;
        if op == b'e' {
            let error = Rejection::decode(&data)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if error.code == ErrorCode::AttachmentClosed {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, error));
            }
        }
        Ok((op, data))
    }
}

#[cfg(test)]
mod tests {
    use super::{PendingAttachment, Replica};
    use anyhow::Result;
    use kade_protocol::terminal::{Address, CURSOR, Position};

    #[test]
    fn reconnect_cannot_change_the_process() -> Result<()> {
        let process = Address::decode(&[1; 48])?;
        let replacement = Address::decode(&[2; 48])?;
        let first = || (CURSOR, Position::new([7; 16], 0).encode().to_vec());
        for address in [replacement, process] {
            let (_, stream) = Replica::new("main").attach(PendingAttachment {
                process,
                first: first(),
            })?;
            let next = stream.detach().attach(PendingAttachment {
                process: address,
                first: first(),
            });
            if address == process {
                drop(next?);
            } else {
                assert!(matches!(next, Err(super::TerminalError::Replaced)));
            }
        }
        Ok(())
    }
}
