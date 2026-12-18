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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lean_replay_windows() {
        let cases = include_str!("../../../tests/fixtures/replay.tsv");
        assert_eq!(cases.lines().count(), 15);

        let mut requests = 0;
        for line in cases.lines() {
            let [runs, first, next, bytes]: [&str; 4] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();

            let mut replay = Replay::new([1; 16]);
            let mut history = Vec::new();
            for run in runs.split(',').filter(|&run| run != "-") {
                let (count, size) = run.split_once('x').unwrap();
                let size = size.parse().unwrap();

                for _ in 0..count.parse::<usize>().unwrap() {
                    let value = u8::try_from(history.len() % 256).unwrap();
                    let frame = TerminalEvent::Output(vec![value; size].into());
                    history.push(frame.clone());
                    replay.push(frame);
                }
            }

            let start = first.parse::<u64>().unwrap();
            let end = next.parse::<u64>().unwrap();
            assert_eq!(replay.position().revision(), end, "{line}");
            assert_eq!(replay.bytes, bytes.parse::<usize>().unwrap(), "{line}");

            for sequence in 0..=end + 1 {
                let after =
                    |generation| replay.after(Cursor::new(StreamId([generation; 16]), sequence));

                let expected = (start..=end)
                    .contains(&sequence)
                    .then(|| &history[usize::try_from(sequence).unwrap()..]);

                assert_eq!(after(1).as_deref(), expected, "{line}: {sequence}");
                assert_eq!(after(2), None, "{line}: {sequence}");
                requests += 2;
            }
        }

        assert_eq!(requests, 3828);
    }

    #[test]
    fn exhausted_sequence_restarts_from_a_fresh_screen() {
        let mut replay = Replay::new([u8::MAX; 16]);
        replay.next = Cursor::new(replay.next.stream(), u64::MAX - 1);
        let before = replay.position();
        let frame = TerminalEvent::Output(b"extra".as_slice().into());

        replay.push(frame.clone());
        let last = replay.position();
        assert_eq!(last.revision(), u64::MAX);
        assert_eq!(replay.after(before).unwrap().len(), 1);

        replay.push(frame.clone());
        let fresh = replay.position();
        assert_eq!(fresh.revision(), 0);
        assert_ne!(fresh.stream(), last.stream());
        assert!(replay.after(before).is_none());
        assert!(replay.after(last).is_none());
        assert_eq!(replay.after(fresh), Some(Vec::new()));

        replay.push(frame);
        assert_eq!(replay.after(fresh).unwrap().len(), 1);
    }
}
