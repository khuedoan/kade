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

impl Dock {
    pub(crate) fn invalidate(&mut self) {
        self.snapshot = None;
        self.selected = None;
    }
}

impl Desktop {
    pub(crate) fn panel_width(&self, width: i32, cx: &App) -> i32 {
        if self.sidebar.focus_mode().is_some() {
            return 0;
        }

        let available = width - self.docked_sidebar_width(width, cx);
        let desired = self
            .machines
            .host_state(cx)
            .and_then(|hosts| hosts.open_panel.as_deref())
            .and_then(|name| self.settings.config.panel_width(name))
            .unwrap_or(0);

        if available < 480 {
            0
        } else {
            desired.min(available - 280)
        }
    }
}
