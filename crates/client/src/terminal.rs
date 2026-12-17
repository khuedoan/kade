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
