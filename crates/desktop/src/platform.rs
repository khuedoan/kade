//! Native window and clipboard integration.

pub(crate) mod keyboard;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod text;

#[cfg(not(target_os = "macos"))]
pub(crate) const fn refresh_badge(_: &mut gpui::App) {}
