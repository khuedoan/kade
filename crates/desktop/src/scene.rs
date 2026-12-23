//! A desktop rendered with in-memory settings and a local PTY event boundary.
//!
//! Call [`prepare`] once per application, then open a GPUI window with [`new`].
//! Use [`Workspace::driver`] to deliver host replies and inspect Kade's view.
//! Send keyboard and pointer events through GPUI's `Window` as in the application.

mod paints;

pub(super) use self::paints::Paints;
pub use self::paints::SurfacePaints;
use super::settings;
pub use kade_config::commands::Builtin;
pub use kade_protocol::terminal::GridSize;
