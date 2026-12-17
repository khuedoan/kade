//! Bind screen state and input to one terminal process and one connection.

mod attachment;
mod handshake;
pub(crate) mod screen;
pub mod viewer;
pub use attachment::{Attachment, TerminalStream};
pub use handshake::Opening;
use kade_protocol::ProcessRef;
use kade_protocol::terminal::{CURSOR, Decoder, Event, Input, RESUMED, TerminalError};
pub use screen::{InputError, Restore, ScreenStatus};
use std::num::NonZeroU64;

/// Keep the original binding until a new host run confirms the same block.
/// Refuse a different block or a replacement in the same run.
#[must_use]
pub fn recovery(previous: ProcessRef, current: Option<ProcessRef>) -> Option<ProcessRef> {
    let next = current.unwrap_or(previous);
    (next == previous || (next.block == previous.block && next.boot != previous.boot))
        .then_some(next)
}

/// One connection to a terminal. Zero denotes a disconnected transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generation(NonZeroU64);

impl Generation {
    /// Convert a transport counter to a live generation.
    #[must_use]
    pub const fn connected(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    /// Check the generation published by the reader.
    #[must_use]
    pub const fn current(self, active: u64) -> bool {
        self.0.get() == active
    }
}

/// Input belongs to the connection on which the user typed it.
///
/// ```compile_fail,E0382
/// use kade_client::terminal::QueuedInput;
/// fn retry(input: QueuedInput, generation: u64) {
///     let _first = input.deliver(generation);
///     let _second = input.deliver(generation);
/// }
/// ```
pub struct QueuedInput<T = Input> {
    generation: Generation,
    input: T,
}

impl<T> QueuedInput<T> {
    /// Queue input only for the active connection.
    pub fn new(issued: u64, active: u64, input: T) -> Option<Self> {
        let generation = Generation::connected(issued)?;
        generation
            .current(active)
            .then_some(Self { generation, input })
    }

    /// Consume the submission once. A reconnect discards stale input.
    pub fn deliver(self, active: u64) -> Option<T> {
        self.generation.current(active).then_some(self.input)
    }
}

/// One viewer retains its decoder across connections to the same terminal.
pub struct Replica<'a> {
    name: &'a str,
    decoder: Decoder,
    process: Option<ProcessRef>,
}

impl<'a> Replica<'a> {
    /// Bind all reconnect requests to the same pane.
    #[must_use]
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            decoder: Decoder::default(),
            process: None,
        }
    }

    /// Validate a new connection before publishing its writer.
    ///
    /// # Errors
    /// Rejects a missing snapshot cursor or a resume without a matching complete screen.
    fn open(&mut self, op: u8, bytes: Vec<u8>) -> Result<Event, TerminalError> {
        if !matches!(op, CURSOR | RESUMED | b'e') {
            return Err(TerminalError::MissingBoundary);
        }
        self.decoder
            .receive(op, bytes)?
            .ok_or(TerminalError::MissingBoundary)
    }

    /// Read a record after the opening handshake.
    ///
    /// # Errors
    /// Rejects another handshake on the same connection or a corrupt record.
    fn receive(&mut self, op: u8, bytes: Vec<u8>) -> Result<Option<Event>, TerminalError> {
        if matches!(op, CURSOR | RESUMED) {
            return Err(TerminalError::DuplicateBoundary);
        }
        self.decoder.receive(op, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcessRef, QueuedInput, Replica, recovery};

    #[test]
    fn lean_queued_submission() {
        for line in include_str!("../tests/fixtures/submission.txt").lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [issued, accepted, active, queued, count] = fields[..] else {
                panic!("{line}")
            };
            let issued = issued.parse().unwrap();
            let mut slot = QueuedInput::new(issued, accepted.parse().unwrap(), b'x');
            assert_eq!(slot.is_some(), queued == "true", "{line}");
            let sent = [active.parse().unwrap(), issued]
                .into_iter()
                .filter_map(|generation| slot.take()?.deliver(generation))
                .count();
            assert_eq!(sent, count.parse::<usize>().unwrap(), "{line}");
        }
    }

    #[test]
    fn lean_recovery_bindings() {
        fn binding(value: &str) -> Option<ProcessRef> {
            if value == "-" {
                return None;
            }
            let [boot, block, process] = value.as_bytes() else {
                panic!("invalid binding {value}")
            };
            let id = |n: &u8| char::from(*n).to_string().repeat(32);
            Some(ProcessRef {
                boot: id(boot).parse().unwrap(),
                block: id(block).parse().unwrap(),
                process: id(process).parse().unwrap(),
            })
        }

        let previous = binding("111").unwrap();
        for trace in include_str!("../tests/fixtures/bindings.tsv").lines() {
            let (candidate, expected) = trace.split_once('\t').unwrap();
            assert_eq!(
                recovery(previous, binding(candidate)),
                binding(expected),
                "{trace}"
            );
        }
    }

    use anyhow::Result;
    use kade_protocol::terminal::{Address, AttachMode, CURSOR, Position, RESUMED};

    #[test]
    fn only_complete_screens_can_resume_at_the_saved_cursor() -> Result<()> {
        let mut view = Replica::new("pane");
        let cursor = Position::new([7; 16], 4).encode();
        view.open(CURSOR, cursor.to_vec())?;
        assert!(view.receive(CURSOR, cursor.to_vec()).is_err());
        assert!(view.receive(b'o', vec![42]).is_err());
        assert!(view.receive(b's', vec![0, 24, 0, 80, 0, 9, 0, 19]).is_err());
        view.receive(b'k', vec![1])?;
        view.receive(b'r', vec![])?;
        let process = Address::decode(&[1; 48])?;
        assert_eq!(
            view.decoder.reconnect_request(process, "pane"),
            Some(Address::Bound(process).open(AttachMode::Watch, "pane"))
        );
        assert!(view.open(RESUMED, cursor.to_vec()).is_err());
        view.open(CURSOR, cursor.to_vec())?;
        view.receive(b'r', vec![])?;
        assert!(
            view.open(RESUMED, Position::new([8; 16], 4).encode().to_vec())
                .is_err()
        );
        view.open(RESUMED, cursor.to_vec())?;
        assert!(view.receive(RESUMED, cursor.to_vec()).is_err());
        Ok(())
    }
}
