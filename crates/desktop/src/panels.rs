use super::settings;
use super::window::Desktop;
use crate::actions::{Command, PaneTarget};
use crate::hosts::Machines;
use crate::settings::Settings;
use gpui::prelude::*;
use gpui::{App, ScrollHandle, Window};
use kade_config::panel::{Content, Pane, Row, Target};
use kade_config::{Config, activity};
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

    pub(crate) fn reload_panel(
        &mut self,
        settings: &Settings,
        machines: &Machines,
        config: &Config,
        cx: &mut Context<Desktop>,
    ) {
        machines.update(cx, |hosts, _| {
            if settings.config.initial_panel() != config.initial_panel()
                || hosts
                    .open_panel
                    .as_deref()
                    .is_some_and(|name| config.panel_width(name).is_none())
            {
                hosts.open_panel = config.initial_panel().map(str::to_owned);
            }
        });

        self.focused = false;
        self.invalidate();
    }

    pub(crate) fn toggle_panel(
        &mut self,
        machines: &Machines,
        name: String,
        cx: &mut Context<Desktop>,
    ) {
        let show = machines.hosts.update(cx, |hosts, _| {
            let show = hosts.open_panel.as_ref() != Some(&name);
            hosts.open_panel = show.then_some(name);
            show
        });

        self.focused = show.unwrap_or(false);
        self.scroll = ScrollHandle::new();
        self.collapsed.clear();
        self.invalidate();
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
