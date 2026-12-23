//! Show the selected hosts in a single list, grouped by priority or session.

use crate::hosts::HostViewId;
mod age;
use gpui::prelude::*;
use gpui::{Div, FontWeight, Role, ScrollHandle, SharedString, Stateful, Window, div, px, rgb};
use kade_protocol::terminal::Activity;

#[derive(PartialEq, Eq)]
enum Section {
    Priority(Activity),
    Session {
        host: HostViewId,
        name: SharedString,
    },
}
