//! Live integration tests for the Nix Linux test shell.
#![cfg(test)]
#![cfg(target_os = "linux")]

mod desktop;
mod fixture;
mod frame_latency;
mod mesh;
#[path = "../../src/ui_trace.rs"]
mod ui_trace;
mod wayland;

use std::env;

#[test]
#[ignore = "use just measure-frame-latency to run the profiled Linux release build"]
fn frame_latency() -> anyhow::Result<()> {
    frame_latency::run()
}

#[test]
#[ignore = "requires a fresh network namespace and the Linux desktop test shell"]
fn iroh_mesh() -> anyhow::Result<()> {
    mesh::run(false)
}

#[test]
#[ignore = "requires a fresh network namespace, netem, and the Linux desktop test shell"]
fn iroh_delayed() -> anyhow::Result<()> {
    mesh::run(true)
}

#[test]
#[ignore = "started by the desktop tests inside a live terminal"]
fn tty_probe_child() -> anyhow::Result<()> {
    let Some(output) = env::var_os("KADE_TEST_TTY_OUTPUT") else {
        return Ok(());
    };

    desktop::input::probe(output.as_ref())
}
