//! Read TCP listeners owned by one live terminal and its children. No network probes.

use crate::blocks::terminal::TerminalProcess;
use crate::platform;
use kade_protocol::tunnel::Listener;

pub(super) fn list(shell: &TerminalProcess) -> Vec<Listener> {
    if shell.finished().is_some() {
        return Vec::new();
    }

    let listeners = platform::listeners(shell.pid);
    if shell.finished().is_some() {
        Vec::new()
    } else {
        listeners
    }
}
