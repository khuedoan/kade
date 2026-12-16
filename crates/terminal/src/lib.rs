//! Terminal state shared by the host, desktop, and rendering tests.

mod cell_size;
mod error;

pub use cell_size::CellSize;
use error::Result;
pub use error::{Error, ExportError};
use ghostty_vt::terminfo;
pub use kade_protocol::terminal::GridSize;

/// Terminal capabilities for the same version of the engine that answers runtime queries.
pub fn terminfo_capabilities() -> impl Iterator<Item = &'static str> {
    terminfo::SOURCE.lines().skip(1)
}
