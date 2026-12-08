use super::TerminalError;

use kade_session::terminal::{Cursor, StreamId};

/// The wire representation of a terminal cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position(pub Cursor);

impl Position {
    /// Construct a position from the two wire fields.
    #[must_use]
    pub const fn new(generation: [u8; 16], sequence: u64) -> Self {
        Self(Cursor::new(StreamId(generation), sequence))
    }

    /// Size of a generation and sequence number on the wire.
    pub const WIDTH: usize = 24;

    /// Write the generation followed by a big-endian sequence number.
    #[must_use]
    pub fn encode(self) -> [u8; Self::WIDTH] {
        let mut bytes = [0; Self::WIDTH];
        bytes[..16].copy_from_slice(&self.0.stream().0);
        bytes[16..].copy_from_slice(&self.0.revision().to_be_bytes());
        bytes
    }

    /// Read a saved position.
    ///
    /// # Errors
    /// Returns an error if the input length differs from [`Self::WIDTH`].
    pub fn decode(bytes: &[u8]) -> Result<Self, TerminalError> {
        let (generation, sequence) = bytes
            .split_first_chunk::<16>()
            .ok_or(TerminalError::Position)?;
        let sequence = sequence.try_into().map_err(|_| TerminalError::Position)?;
        Ok(Self::new(*generation, u64::from_be_bytes(sequence)))
    }

    /// Encode a resume request for the named pane.
    #[must_use]
    pub fn request(self, name: &str, mode: FocusMode) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1 + Self::WIDTH + name.len());
        ResumeRequest {
            mode,
            name,
            position: self,
        }
        .encode_into(&mut bytes);
        bytes
    }
}

/// How a viewer participates in automatic focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FocusMode {
    /// Request automatic focus.
    Active = 0,
    /// Keep the current focus.
    Watch = 1,
}

/// A replay request borrowed from a terminal frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResumeRequest<'frame> {
    /// Name of the existing terminal.
    pub name: &'frame str,
    /// Last complete replay boundary on the client.
    pub position: Position,
    /// Whether to request focus when the viewer returns.
    pub mode: FocusMode,
}

impl<'frame> ResumeRequest<'frame> {
    pub(super) fn encode_into(self, bytes: &mut Vec<u8>) {
        bytes.push(self.mode as u8);
        bytes.extend(self.position.encode());
        bytes.extend(self.name.as_bytes());
    }

    /// Read the mode byte, replay cursor and terminal name.
    ///
    /// # Errors
    /// Reject unknown modes, short cursors, empty names and invalid UTF-8.
    pub fn decode(bytes: &'frame [u8]) -> Result<Self, TerminalError> {
        let (mode, body) = match bytes {
            [0, body @ ..] => (FocusMode::Active, body),
            [1, body @ ..] => (FocusMode::Watch, body),
            _ => return Err(TerminalError::Resume),
        };
        if body.len() <= Position::WIDTH {
            return Err(TerminalError::Resume);
        }
        let (position, name) = body.split_at(Position::WIDTH);
        Ok(Self {
            name: str::from_utf8(name)?,
            position: Position::decode(position)?,
            mode,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{FocusMode, Position, ResumeRequest};
    use anyhow::Result;

    const CURSOR: Position = Position::new(*b"0123456789abcdef", 0x0102_0304_0506_0708);

    #[test]
    fn resume_keeps_the_mode_byte_before_the_cursor_and_name() -> Result<()> {
        for (mode, flag) in [(FocusMode::Active, 0), (FocusMode::Watch, 1)] {
            let mut bytes = vec![flag];
            bytes.extend_from_slice(b"0123456789abcdef");
            bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            bytes.extend_from_slice(b"main");

            assert_eq!(CURSOR.request("main", mode), bytes);
            assert_eq!(
                ResumeRequest::decode(&bytes)?,
                ResumeRequest {
                    name: "main",
                    position: CURSOR,
                    mode
                }
            );
        }
        Ok(())
    }

    #[test]
    fn resume_rejects_unknown_modes_and_missing_or_invalid_names() {
        let mut bytes = CURSOR.request("x", FocusMode::Watch);
        for end in 0..bytes.len() {
            assert!(
                ResumeRequest::decode(&bytes[..end]).is_err(),
                "prefix length {end}"
            );
        }

        for flag in 2..=u8::MAX {
            bytes[0] = flag;
            assert!(ResumeRequest::decode(&bytes).is_err(), "flag {flag}");
        }

        bytes[0] = 1;
        bytes[1 + Position::WIDTH] = 0xff;
        ResumeRequest::decode(&bytes).expect_err("Invalid UTF-8 pane name");
    }
}
