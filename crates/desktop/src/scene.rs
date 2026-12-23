//! A desktop rendered with in-memory settings and a local PTY event boundary.
//!
//! Call [`prepare`] once per application, then open a GPUI window with [`new`].
//! Use [`Workspace::driver`] to deliver host replies and inspect Kade's view.
//! Send keyboard and pointer events through GPUI's `Window` as in the application.

mod host;
#[cfg(all(target_os = "macos", feature = "frame-trace"))]
pub mod metal;
mod paints;
mod state;

pub(super) use self::host::Services;
pub use self::host::{HostEvent, HostStream, Input, TerminalEvent};
pub(super) use self::paints::Paints;
pub use self::paints::SurfacePaints;
pub use self::state::{PaneState, State};
pub use super::hosts::HostDeck as Workspace;
use super::settings;
use crate::window::Desktop;
use gpui::{App, Context, Entity, Window};
pub use kade_config::commands::Builtin;
pub use kade_protocol::terminal::GridSize;

/// A handle to the active desktop. Drop it before the next independent scene.
#[derive(Clone)]
pub struct Driver {
    desktop: Entity<Desktop>,
}
