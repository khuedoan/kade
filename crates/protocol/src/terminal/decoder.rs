use super::{
    Address, AttachMode, AttachRequest, CONTROL_STATE, CURSOR, ControlState, FocusMode, GridSize,
    INITIAL_SIZE, Position, ProcessRef, ProgramStatus, RESUMED, ResumeRequest,
    SNAPSHOT_RECORD_LIMIT, TerminalError,
};
use crate::Rejection;
use crate::frame::FRAME_LIMIT;
use std::mem;

/// The part of the restore sequence that ended at this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotMarker {
    /// The visible screen is complete. History can follow.
    Screen,
    /// Another history record is complete.
    History,
    /// The snapshot is complete and the viewer can resume from this position.
    End,
    /// The initial byte replay finished without a screen snapshot.
    ReplayReady,
}

/// A complete terminal event ready for the viewer to apply.
pub enum Event {
    /// Live program output.
    Output(Vec<u8>),
    /// The host ended synchronized output after a timeout.
    Released,
    /// Output used to rebuild an initial screen.
    Replay(Vec<u8>),
    /// A restore marker and its accumulated record bytes.
    Snapshot(SnapshotMarker, Vec<u8>),

    /// A live program copied text. Never part of the screen replay.
    ClipboardWrite(String),
    /// Updated program status.
    Program(ProgramStatus),
    /// Updated pane control state for this viewer.
    Control(ControlState),
    /// Updated size claim. This does not grant permission to send input.
    SizeControl(ControlState),
    /// The host could not accept the input in its current mode.
    InputRejected,
    /// The host resized the terminal.
    Resized(super::Geometry),

    /// The terminal process ended.
    Exited,
    /// The host accepted the saved cursor.
    Resumed,
    /// The host started a fresh restore sequence.
    Reset,
}

#[derive(Default)]
enum Restore {
    #[default]
    Waiting,
    Started,
    History,
    Complete,
}

/// Join snapshot fragments and track the last complete replay position for one viewer.
#[derive(Default)]
pub struct Decoder {
    restore: Restore,
    record: Vec<u8>,
    position: Option<Position>,
}

fn resize(bytes: &[u8]) -> Result<Event, TerminalError> {
    GridSize::decode(bytes)
        .map(Event::Resized)
        .ok_or(TerminalError::Dimensions)
}

impl Decoder {
    /// A partial snapshot has no usable replay cursor. Request a fresh screen
    /// without creating a new shell or taking control.
    #[must_use]
    pub fn reconnect_request<'a>(
        &self,
        process: ProcessRef,
        name: &'a str,
    ) -> Option<AttachRequest<'a>> {
        let position = self.position?;
        Some(match self.restore {
            Restore::Complete => AttachRequest::Resume {
                process,
                request: ResumeRequest {
                    name,
                    position,
                    mode: FocusMode::Watch,
                },
            },
            Restore::Waiting | Restore::Started | Restore::History => AttachRequest::Open {
                address: Address::Bound(process),
                name,
                mode: AttachMode::Watch,
            },
        })
    }

    /// Get a cursor only after the entire restore sequence is complete.
    #[must_use]
    pub const fn position(&self) -> Option<Position> {
        if matches!(self.restore, Restore::Complete) {
            self.position
        } else {
            None
        }
    }

    /// Decode one frame. A partial record returns `Ok(None)`.
    ///
    /// # Errors
    /// Returns an error for invalid or out-of-order frames, oversized records, host errors, a
    /// mismatched resume position or an exhausted sequence number.
    pub fn receive(&mut self, op: u8, data: Vec<u8>) -> Result<Option<Event>, TerminalError> {
        let event = match (op, data.as_slice()) {
            (CURSOR, _) => {
                self.position = Some(Position::decode(&data)?);
                self.restore = Restore::Waiting;
                self.record.clear();
                Event::Reset
            }
            (RESUMED, _) => {
                let position = Position::decode(&data)?;
                if self.position() != Some(position) {
                    return Err(TerminalError::Changed);
                }
                Event::Resumed
            }

            (b'o' | b's', _)
                if self.position.is_some()
                    && matches!(self.restore, Restore::Waiting | Restore::Started) =>
            {
                return Err(TerminalError::Incomplete);
            }
            (b'o', []) => Event::Released,
            (b'o', _) => Event::Output(data),
            (b'j', _) if matches!(self.restore, Restore::Waiting | Restore::Started) => {
                self.restore = Restore::Started;
                Event::Replay(data)
            }
            (super::CLIPBOARD_WRITE, [_, ..]) if data.len() <= FRAME_LIMIT => {
                Event::ClipboardWrite(String::from_utf8(data).map_err(|_| TerminalError::Frame)?)
            }
            (b'm', _) => Event::Program(serde_json::from_slice(&data)?),
            (super::INTENT, []) => Event::InputRejected,
            (super::SIZE_STATE, [state]) => Event::SizeControl(ControlState::decode(*state)?),
            (CONTROL_STATE, [state]) => Event::Control(ControlState::decode(*state)?),
            (INITIAL_SIZE, bytes)
                if matches!(self.restore, Restore::Waiting) && self.position.is_some() =>
            {
                let size = resize(bytes)?;
                self.restore = Restore::Started;
                size
            }
            (b's', bytes) => resize(bytes)?,

            (b'k', _) if !matches!(self.restore, Restore::Complete) => {
                if data.len() > SNAPSHOT_RECORD_LIMIT - self.record.len() {
                    return Err(TerminalError::RecordLimit);
                }
                if matches!(self.restore, Restore::Waiting) {
                    self.restore = Restore::Started;
                }
                if self.record.is_empty() {
                    self.record = data;
                } else {
                    self.record.extend(data);
                }
                return Ok(None);
            }

            (b'r', []) if matches!(self.restore, Restore::Waiting | Restore::Started) => {
                let marker = if self.record.is_empty() {
                    self.restore = Restore::Complete;
                    SnapshotMarker::ReplayReady
                } else {
                    self.restore = Restore::History;
                    SnapshotMarker::Screen
                };
                Event::Snapshot(marker, mem::take(&mut self.record))
            }
            (b'p', []) if matches!(self.restore, Restore::History) => {
                Event::Snapshot(SnapshotMarker::History, mem::take(&mut self.record))
            }
            (b'd', []) if matches!(self.restore, Restore::History) => {
                self.restore = Restore::Complete;
                Event::Snapshot(SnapshotMarker::End, mem::take(&mut self.record))
            }

            (b'e', _) => {
                return Err(Rejection::decode(&data)?.into());
            }
            (b'x', []) => Event::Exited,
            _ => return Err(TerminalError::Frame),
        };

        if matches!(op, b'o' | b's')
            && let Some(position) = &mut self.position
        {
            position.0 = position.0.advance().ok_or(TerminalError::Exhausted)?;
        }

        Ok(Some(event))
    }
}

#[cfg(test)]
mod tests {
    use super::{Decoder, Event, SnapshotMarker};
    use crate::terminal::{CURSOR, Position};
    use anyhow::Result;

    #[test]
    fn replay_sequence_cannot_wrap_to_a_previous_screen() -> Result<()> {
        let cursor = Position::new([7; 16], u64::MAX);
        let mut decoder = Decoder::default();
        decoder.receive(CURSOR, cursor.encode().to_vec())?;
        decoder.receive(b'r', vec![])?;

        for (kind, bytes) in [(b'o', vec![42]), (b's', vec![0, 24, 0, 80, 0, 9, 0, 19])] {
            assert!(decoder.receive(kind, bytes).is_err());
            assert_eq!(decoder.position(), Some(cursor));
        }
        Ok(())
    }

    #[test]
    fn live_output_does_not_interrupt_snapshot_records() -> Result<()> {
        let mut decoder = Decoder::default();
        assert!(decoder.receive(b'k', b"first".to_vec())?.is_none());
        assert!(decoder.receive(b'k', b" screen".to_vec())?.is_none());
        assert!(matches!(
            decoder.receive(b'r', vec![])?,
            Some(Event::Snapshot(SnapshotMarker::Screen, bytes)) if bytes == b"first screen"
        ));

        assert!(decoder.receive(b'k', b"history".to_vec())?.is_none());
        assert!(matches!(
            decoder.receive(b'o', b"live".to_vec())?,
            Some(Event::Output(bytes)) if bytes == b"live"
        ));
        assert!(matches!(
            decoder.receive(b'p', vec![])?,
            Some(Event::Snapshot(SnapshotMarker::History, bytes)) if bytes == b"history"
        ));

        assert!(decoder.receive(b'd', vec![])?.is_some());
        assert!(decoder.receive(b'p', vec![]).is_err());
        Ok(())
    }
}
