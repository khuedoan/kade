use std::num::TryFromIntError;
use std::{io, result};
use thiserror::Error;

/// A terminal operation could not be encoded, applied or displayed.
#[derive(Debug, Error)]
pub enum Error {
    /// The emulator could not complete the requested operation.
    #[error(transparent)]
    Engine(#[from] ghostty_vt::Error),
    /// The encoded paste exceeds the input limit or could not be serialized.
    #[error(transparent)]
    Paste(#[from] io::Error),
    /// A row or column falls outside the supported integer range.
    #[error("Terminal coordinate out of range")]
    Coordinate(#[from] TryFromIntError),
    /// A saved grid cannot be divided into whole nonzero cells.
    #[error("Invalid snapshot grid")]
    Grid,
    /// A cell has zero width or height.
    #[error("Invalid cell dimensions")]
    CellSize,
    /// A page was received without an active restore.
    #[error("Snapshot history arrived before the screen")]
    History,
    /// The end marker did not match the decoder state.
    #[error("Unexpected snapshot record")]
    Snapshot,
    /// The input contains no file or a path with a control character.
    #[error("Invalid file path")]
    FilePath,
    /// Pointer coordinates must be finite.
    #[error("Invalid pointer position")]
    Pointer,
    /// The mouse event has unknown modifier bits.
    #[error("Invalid mouse modifiers")]
    MouseModifiers,
    /// The key event has unknown modifier bits.
    #[error("Invalid terminal key modifiers")]
    KeyModifiers,
    /// A consumed modifier was absent from the key event.
    #[error("Invalid consumed modifiers")]
    ConsumedModifiers,
    /// The key does not have an input encoding.
    #[error("Invalid terminal key")]
    Key,
}

pub(crate) type Result<T> = result::Result<T, Error>;

/// The terminal could not produce a complete screen export.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum ExportError {
    /// The complete output would exceed the caller's byte limit.
    #[error("Terminal export exceeds its byte limit")]
    Limit,
    /// The cursor position could not be mapped to the active screen.
    #[error("Cannot locate the terminal cursor")]
    Cursor,
    /// The emulator refused the selection or failed to format it.
    #[error(transparent)]
    Engine(#[from] ghostty_vt::Error),
}
