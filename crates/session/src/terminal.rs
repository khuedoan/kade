//! Host execution, attachment control and the ordered display stream.

mod control;
mod cursor;
pub mod flow;
mod grid;

pub use control::{Claimant, Claims, ClientKey, Priority};
pub use cursor::{Cursor, StreamId};
pub use grid::Grid;
use std::sync::Arc;

/// Check the terminal ID length and its ASCII letters, digits, dashes and underscores.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Only these changes advance the stream cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TerminalEvent {
    /// Bytes already consumed by the host emulator.
    Output(Arc<[u8]>),
    /// The worker released synchronized output without consuming PTY bytes.
    Released,
    /// A successful PTY resize.
    Resized(Grid),
}
