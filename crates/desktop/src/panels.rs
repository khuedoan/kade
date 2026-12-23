use super::settings;
use super::window::Desktop;
use crate::actions::{Command, PaneTarget};
use gpui::prelude::*;
use gpui::{App, ScrollHandle, Window};
use kade_config::panel::{Content, Pane, Row, Target};
use std::collections::HashSet;

#[derive(PartialEq, Eq)]
struct Snapshot {
    name: String,
    host: String,
    panes: Vec<(Pane, PaneTarget)>,
}

#[derive(Default)]
pub(crate) struct Dock {
    snapshot: Option<Snapshot>,
    rows: Vec<Row>,

    collapsed: HashSet<String>,
    selected: Option<usize>,
    pub(crate) focused: bool,
    scroll: ScrollHandle,

    watching: bool,
}
