//! Native window and clipboard integration.

mod clipboard;
pub(crate) mod keyboard;
pub(crate) mod login;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod text;

#[cfg(target_os = "macos")]
pub(crate) use macos::badge::refresh as refresh_badge;

#[cfg(not(target_os = "macos"))]
pub(crate) const fn refresh_badge(_: &mut gpui::App) {}
