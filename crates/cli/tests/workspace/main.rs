//! Exercise the workspace through the running host and its public commands.

#![cfg(test)]

mod activity;
mod agents;
mod api_errors;
mod automation;
mod blocks;
mod capacity;
mod chunks;
mod cli;
mod clients;
mod close_replay;
mod config;
mod control;
mod events;
mod file_windows;
mod fixture;
mod flow;
mod focus;
mod graphics;
mod hangup;
mod headless;
mod inspect;
mod launch;
mod launch_attach;
mod listing;
mod lua;
mod placement;
mod recovery;
mod reference;
mod rename;
mod reservations;
mod restart;
mod restore;
mod session_creation;
#[path = "../support/mod.rs"]
mod support;
mod swap;
mod tab_selection;
mod tabs;
mod targets;
mod terminal;
mod terminfo;
mod tty;
mod undo;
mod update;
mod window_build;
