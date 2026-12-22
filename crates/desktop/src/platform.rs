//! Native window and clipboard integration.

pub(crate) mod keyboard;
pub(crate) mod text;

#[cfg(not(target_os = "macos"))]
pub(crate) const fn refresh_badge(_: &mut gpui::App) {}
