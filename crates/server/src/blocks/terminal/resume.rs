use kade_session::terminal::{Cursor, StreamId, TerminalEvent};
use std::collections::VecDeque;

const MAX_BYTES: usize = 256 * 1024;
const MAX_FRAMES: usize = 256;

pub(super) struct Replay {
    next: Cursor,
    frames: VecDeque<TerminalEvent>,
    bytes: usize,
}

fn payload_bytes(change: &TerminalEvent) -> usize {
    match change {
        TerminalEvent::Output(bytes) => bytes.len(),
        TerminalEvent::Released => 0,
        TerminalEvent::Resized(_) => 8,
    }
}

impl Replay {
    pub(super) const fn new(generation: [u8; 16]) -> Self {
        Self {
            next: Cursor::new(StreamId(generation), 0),
            frames: VecDeque::new(),
            bytes: 0,
        }
    }

    pub(super) const fn position(&self) -> Cursor {
        self.next
    }

    pub(super) fn push(&mut self, change: TerminalEvent) {
        let Some(next) = self.next.advance() else {
            *self = Self::new(*uuid::Uuid::new_v4().as_bytes());
            return;
        };
        self.next = next;
        self.bytes += payload_bytes(&change);
        self.frames.push_back(change);

        while self.bytes > MAX_BYTES || self.frames.len() > MAX_FRAMES {
            self.bytes -= payload_bytes(&self.frames.pop_front().expect("retained output"));
        }
    }

    pub(super) fn after(&self, position: Cursor) -> Option<Vec<TerminalEvent>> {
        let count = self.next.distance_from(position)?;
        let start = self.frames.len().checked_sub(count)?;
        Some(self.frames.range(start..).cloned().collect())
    }
}
