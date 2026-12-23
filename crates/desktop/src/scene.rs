//! A desktop rendered with in-memory settings and a local PTY event boundary.
//!
//! Call [`prepare`] once per application, then open a GPUI window with [`new`].
//! Use [`Workspace::driver`] to deliver host replies and inspect Kade's view.
//! Send keyboard and pointer events through GPUI's `Window` as in the application.

mod host;
mod paints;
mod state;

pub(super) use self::host::Services;
pub use self::host::{HostEvent, HostStream, Input, TerminalEvent};
pub(super) use self::paints::Paints;
pub use self::paints::SurfacePaints;
pub use self::state::{PaneState, State};
use super::settings;
pub use kade_config::commands::Builtin;
pub use kade_protocol::terminal::GridSize;
