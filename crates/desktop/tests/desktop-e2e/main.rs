//! Live integration tests for the Nix Linux test shell.
#![cfg(test)]
#![cfg(target_os = "linux")]

mod fixture;
#[path = "../../src/ui_trace.rs"]
mod ui_trace;

use std::env;
