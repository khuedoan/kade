//! Show the selected hosts in a single list, grouped by priority or session.

use crate::hosts::HostViewId;
mod age;
mod reports;
mod tooltip;
use self::tooltip::ActivityTooltip;
use crate::components::chrome::{ActivityIndicator, metrics};
use gpui::prelude::*;
use gpui::{Div, FontWeight, Role, ScrollHandle, SharedString, Stateful, Window, div, px, rgb};
use kade_protocol::terminal::Activity;
use std::time::Instant;

struct Report {
    hint: ActivityTooltip,
    title: String,
    pane_label: String,
    location: String,
    context: SharedString,

    detail: String,
    state: Activity,
    changed: Option<Instant>,

    indicator: Option<ActivityIndicator>,
    icon: Option<&'static str>,
    selected: bool,
}

#[derive(PartialEq, Eq)]
enum Section {
    Priority(Activity),
    Session {
        host: HostViewId,
        name: SharedString,
    },
}
