//! Live integration tests for the Nix Linux test shell.
#![cfg(test)]
#![cfg(target_os = "linux")]

mod desktop;
mod fixture;
mod mesh;
#[path = "../../src/ui_trace.rs"]
mod ui_trace;
mod wayland;

use std::env;

#[test]
#[ignore = "started by the desktop tests inside a live terminal"]
fn tty_probe_child() -> anyhow::Result<()> {
    let Some(output) = env::var_os("KADE_TEST_TTY_OUTPUT") else {
        return Ok(());
    };

    desktop::input::probe(output.as_ref())
}
