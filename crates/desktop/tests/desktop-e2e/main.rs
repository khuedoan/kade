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
