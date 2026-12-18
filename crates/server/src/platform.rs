//! What only the operating system can tell about another process.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use kade_protocol::tunnel::Listener;
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
pub(crate) use system::{arguments, directory, executable, listeners, output, stat};

/// The longest command line that Kade inspects.
const ARGUMENT_LIMIT: usize = 65_536;
/// Bounds on one search for listening ports.
const PROCESS_LIMIT: usize = 128;

/// One moment in the life of a process. The start time tells a reused ID apart.
#[derive(Clone, Copy)]
pub(crate) struct Stat {
    pub user: u32,
    pub parent: u32,
    pub group: u32,
    pub session: u32,
    /// Device number of the controlling terminal, or zero.
    pub terminal: u64,
    /// Foreground process group of that terminal.
    pub foreground: Option<u32>,
    pub start: u64,
}

/// A process name can contain control characters. Keep the length that Linux reports.
fn label(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_control())
        .take(Listener::NAME_LIMIT)
        .collect()
}
