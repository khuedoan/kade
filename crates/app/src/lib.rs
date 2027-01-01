//! Shared GPUI application for desktop and mobile.

mod actions;
mod activity;
#[cfg(target_os = "android")]
pub mod android;
mod blocks;
#[cfg(any(test, target_os = "ios", target_os = "android"))]
mod camera;
mod components;
mod file_watch;
mod hosts;
mod notifications;
mod palette;
mod platform;
#[cfg(feature = "scene")]
pub mod scene;
mod settings;
mod sidebar;
mod tabs;
mod window;
mod workspace;

pub mod connection;
mod cycle;
#[cfg(feature = "frame-trace")]
mod frame_recorder;
mod layout;
mod query;
mod resume;
mod session;
mod startup;
#[cfg(feature = "frame-trace")]
mod ui_trace;

pub use crate::components::chrome::{metrics, sidebar_colors};
pub use crate::components::navigation::PaneBounds;
pub use crate::components::{Icons, Screen, WORKSPACE_SIDEBAR_WIDTH, invitation_qr};
pub use crate::startup::run;
use kade_config::theme;

#[cfg(test)]
pub(crate) fn test_pane(number: usize) -> kade_client::PaneId {
    kade_client::PaneIds::new().nth(number - 1).unwrap()
}
