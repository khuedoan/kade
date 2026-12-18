//! Build a consistent first screen at one replay position.

use super::TerminalBlock;
use crate::blocks::terminal::{Delivery, Frame, ViewStart};
use kade_protocol::api::block::{CaptureFormat, CaptureRange};
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_protocol::terminal::{self, CURSOR, GridSize, INITIAL_SIZE, Position, RESUMED};
use kade_session::terminal::{Grid, TerminalEvent};
use std::io::{Result, Write};
use std::sync::Arc;

const HISTORY_GAP: &[u8] = b"\x1bc[Kade: history expired; showing live output]\r\n";

pub(in crate::blocks::terminal) struct Initial {
    pub(in crate::blocks::terminal) delivery: Delivery,
    pub(in crate::blocks::terminal) id: u64,
    status: Option<Arc<[u8]>>,
    position: Option<Position>,
    contents: Contents,
}

enum Contents {
    Resume(Position, Vec<TerminalEvent>),
    Snapshot(Vec<u8>, Vec<(usize, u8)>),
    Replay(Vec<u8>, Option<Grid>),
}

impl TerminalBlock {
    pub(super) fn initial(&self, id: u64, view: ViewStart) -> Initial {
        let screen = view != ViewStart::Plain;
        let contents = if let ViewStart::Screen {
            position: Some(start),
            ..
        } = view
            && let Some(frames) = self.replay.after(start.0)
        {
            Contents::Resume(start, frames)
        } else if screen && let Some(snapshot) = self.snapshot() {
            snapshot
        } else {
            let bytes = self.history.clone().unwrap_or_else(|| {
                self.capture(CaptureFormat::Vt, CaptureRange::Screen)
                    .unwrap_or_else(|_| HISTORY_GAP.to_vec())
            });
            Contents::Replay(bytes, screen.then_some(self.grid))
        };

        Initial {
            delivery: Delivery::default(),
            id,
            status: screen.then(|| self.status.bytes()),
            position: screen.then(|| Position(self.replay.position())),
            contents,
        }
    }

    fn snapshot(&self) -> Option<Contents> {
        let bytes = self.terminal.as_ref()?.snapshot().ok()?;
        let spans = terminal::snapshot_spans(&bytes)?;
        Some(Contents::Snapshot(bytes, spans))
    }
}

fn chunks(output: &mut dyn Write, kind: u8, data: &[u8]) -> Result<()> {
    for bytes in data.chunks(FRAME_LIMIT) {
        frame::write_frame(output, kind, bytes)?;
    }

    Ok(())
}

impl Initial {
    pub(super) const fn start(&self, current: Position) -> Position {
        match &self.contents {
            Contents::Resume(start, _) => *start,
            _ => current,
        }
    }

    pub(in crate::blocks::terminal) const fn can_resize(&self) -> bool {
        matches!(
            self.contents,
            Contents::Resume(..) | Contents::Replay(_, None)
        )
    }

    pub(in crate::blocks::terminal) fn write(
        self,
        output: &mut dyn Write,
        receive: &flume::Receiver<Frame>,
    ) -> Result<()> {
        let status = |output: &mut dyn Write| -> Result<()> {
            if let Some(status) = &self.status {
                frame::write_frame(output, b'm', status)?;
            }
            Ok(())
        };

        if let Contents::Resume(start, frames) = self.contents {
            frame::write_frame(output, RESUMED, &start.encode())?;

            for change in frames {
                let Some(Frame(op, bytes)) = self.delivery.admit(Frame::from(change)) else {
                    return Ok(());
                };
                frame::write_frame(output, op, &bytes)?;
            }

            return status(output);
        }

        if let Some(position) = self.position {
            frame::write_frame(output, CURSOR, &position.encode())?;
        }

        if let Contents::Replay(data, size) = self.contents {
            if let Some(size) = size {
                frame::write_frame(output, INITIAL_SIZE, &GridSize::encode(size))?;
                chunks(output, b'j', &data)?;
                frame::write_frame(output, b'r', &[])?;
            } else {
                chunks(output, b'o', &data)?;
            }

            return status(output);
        }

        if let Contents::Snapshot(data, spans) = self.contents {
            let mut start = 0;
            for (end, marker) in spans {
                chunks(output, b'k', &data[start..end])?;
                frame::write_frame(output, marker, &[])?;

                if marker == b'r' {
                    status(output)?;
                }

                if let Ok(frame) = receive.try_recv()
                    && let Some(Frame(op, bytes)) = self.delivery.admit(frame)
                {
                    frame::write_frame(output, op, &bytes)?;
                }

                start = end;
            }
        }

        Ok(())
    }
}
