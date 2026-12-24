use crate::hosts::HostViewId;
mod render;
#[cfg(all(test, feature = "visual-tests"))]
mod tests;

use super::settings;
use super::window::Desktop;
use crate::actions::{Command, PaneTarget};
use crate::hosts::Machines;
use crate::settings::Settings;
use gpui::prelude::*;
use gpui::{App, ScrollHandle, Window};
use kade_client::terminal::ScreenStatus as Status;
use kade_config::panel::{Content, Pane, Row, Target};
use kade_config::{Config, activity};
use kade_protocol::ProcessRef;
use kade_protocol::api::activity::PaneActivity;
use std::collections::HashSet;
use std::time::Duration;

fn process_key(host: HostViewId, address: ProcessRef) -> String {
    format!("{}:host:{address}", host.key())
}

fn host_report(report: Option<&PaneActivity>) -> (&'static str, &str) {
    report.map_or(("idle", ""), |row| {
        (activity::state_name(row.activity), row.summary.as_str())
    })
}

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

    fn visible(&self) -> impl Iterator<Item = (usize, bool)> + '_ {
        let mut hidden = None;
        self.rows
            .iter()
            .enumerate()
            .filter_map(move |(index, row)| {
                if hidden.is_some_and(|depth| row.depth > depth) {
                    return None;
                }

                let collapsed =
                    matches!(&row.target, Some(Target::Tree(id)) if self.collapsed.contains(id));
                hidden = collapsed.then_some(row.depth);
                Some((index, collapsed))
            })
    }

    fn selected_target(&self) -> Option<Target> {
        self.rows.get(self.selected?)?.target.clone()
    }

    fn navigate(&mut self, delta: isize) {
        let actions: Vec<_> = self
            .visible()
            .enumerate()
            .filter_map(|(visible, (row, _))| {
                self.rows[row].target.is_some().then_some((visible, row))
            })
            .collect();

        let at = actions
            .iter()
            .position(|&(_, row)| Some(row) == self.selected)
            .map_or(0, |at| {
                at.saturating_add_signed(delta).min(actions.len() - 1)
            });

        self.selected = actions.get(at).map(|&(visible, row)| {
            self.scroll.scroll_to_item(visible);
            row
        });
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

    fn watch_panel(&mut self, cx: &Context<Desktop>) {
        if self.watching {
            return;
        }

        self.watching = true;
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            loop {
                executor.timer(Duration::from_millis(500)).await;
                let watching = view.update(cx, |app, cx| {
                    let name = app
                        .machines
                        .host_state(cx)
                        .and_then(|hosts| hosts.open_panel.clone());

                    if let Some(name) = name
                        && app.machines.is_visible_host(cx)
                        && app.sidebar.focus_mode().is_none()
                    {
                        if app.update_panel(name, cx) {
                            cx.notify();
                        }
                        true
                    } else {
                        app.panel.watching = false;
                        app.panel.focused = false;
                        app.panel.invalidate();
                        false
                    }
                });

                if !matches!(watching, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Desktop {
    fn panel_snapshot(&self, name: String, cx: &Context<Self>) -> Snapshot {
        let mut snapshot = Snapshot {
            name,
            host: self.workspace.host_display_name(),
            panes: Vec::new(),
        };

        for (host, app) in self.host_views(cx) {
            let active = host == HostViewId::current(cx);
            let label = app.workspace.host_display_name();
            let mut seen = HashSet::new();

            for tab in app.workspace.tabs().iter() {
                for id in tab.layout.pane_ids() {
                    let Some(pane) = app.workspace.panes().get(&id) else {
                        continue;
                    };

                    seen.insert(pane.resource.as_str());
                    let process = if matches!(pane.status, Status::Dormant) {
                        app.workspace
                            .catalog()
                            .presented_process(&pane.resource, pane.process)
                    } else {
                        pane.process
                    };
                    let (activity, detail) = match pane.status {
                        Status::Dormant => host_report(
                            app.workspace
                                .host_activity()
                                .get(&pane.resource)
                                .filter(|row| Some(row.address) == process),
                        ),
                        Status::Live => (
                            activity::state_name(pane.activity()),
                            pane.activity_detail.as_str(),
                        ),
                        Status::Connecting => ("connecting", ""),
                        Status::Backpressure => ("busy", pane.activity_detail.as_str()),
                        _ => ("disconnected", ""),
                    };

                    snapshot.panes.push((
                        Pane {
                            key: process.map_or_else(
                                || format!("{}:view:{id}", host.key()),
                                |address| process_key(host, address),
                            ),
                            host: label.clone(),
                            tab: app.workspace.tab_label(&app.settings, tab).to_owned(),
                            resource: pane.resource.clone(),
                            label: app.workspace.pane_label(pane).to_owned(),
                            activity,
                            detail: detail.to_owned(),
                            focused: active
                                && app.workspace.active_tab_in_scope()
                                && app.workspace.layout().focused() == Some(id),
                        },
                        if active {
                            PaneTarget::Attached(id)
                        } else {
                            PaneTarget::View { host, pane: id }
                        },
                    ));
                }
            }

            if !app.workspace.catalog().connected() {
                continue;
            }

            for pane in app
                .workspace
                .catalog()
                .terminals()
                .filter(|p| !seen.contains(p.name))
            {
                let address = pane.process;
                let (activity, detail) = host_report(app.workspace.host_activity().get(pane.name));
                let tab = app.workspace.catalog().containing(pane.name);

                snapshot.panes.push((
                    Pane {
                        key: process_key(host, address),
                        host: label.clone(),
                        tab: tab.map_or_default(|t| {
                            app.workspace.hosted_tab_label(&app.settings, t).to_owned()
                        }),
                        resource: pane.name.to_owned(),
                        label: pane.label().to_owned(),
                        activity,
                        detail: detail.to_owned(),
                        focused: false,
                    },
                    PaneTarget::Activity { host, address },
                ));
            }
        }

        snapshot
    }

    fn update_panel(&mut self, name: String, cx: &Context<Self>) -> bool {
        let snapshot = self.panel_snapshot(name, cx);
        if self.panel.snapshot.as_ref() == Some(&snapshot) {
            return false;
        }

        let first_render = self.panel.snapshot.is_none();
        let selected = self.panel.selected_target();

        self.panel.rows = self
            .settings
            .config
            .render_panel(
                &snapshot.name,
                &snapshot.host,
                snapshot.panes.iter().map(|(pane, _)| pane),
            )
            .unwrap_or_else(|error| {
                vec![Row {
                    depth: 0,
                    content: Content::Text(format!("Cannot draw panel. {error}")),
                    target: None,
                }]
            });
        self.panel.snapshot = Some(snapshot);

        self.panel.collapsed.retain(|id| {
            self.panel
                .rows
                .iter()
                .any(|row| matches!(&row.target, Some(Target::Tree(other)) if id == other))
        });

        self.panel.selected = selected.and_then(|target| {
            self.panel.visible().find_map(|(i, _)| {
                (self.panel.rows[i].target.as_ref() == Some(&target)).then_some(i)
            })
        });
        if self.panel.focused && (first_render || self.panel.selected.is_some()) {
            self.panel.navigate(0);
        }

        true
    }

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

    fn panel_focus_target(&self, key: &str, cx: &Context<Self>) -> Option<PaneTarget> {
        let panel = self.panel.snapshot.as_ref()?;
        self.panel_snapshot(panel.name.clone(), cx)
            .panes
            .into_iter()
            .find_map(|(pane, target)| (pane.key == key).then_some(target))
    }

    fn press_panel(&mut self, target: Target, w: &Window, cx: &mut Context<Self>) {
        match target {
            Target::Tree(id) => {
                if !self.panel.collapsed.remove(&id) {
                    self.panel.collapsed.insert(id.clone());
                }

                self.panel.selected = self.panel.rows.iter().position(
                    |row| matches!(&row.target,Some(Target::Tree(other)) if &id == other),
                );
                cx.notify();
            }
            Target::Action(name) => {
                let command =
                    settings::command_from_id(&name).unwrap_or(Command::CustomAction(name));
                self.run(&command, w, cx);
            }
            Target::Focus(key) => {
                if let Some(target) = self.panel_focus_target(&key, cx) {
                    self.run(&Command::FocusPane(target), w, cx);
                } else {
                    self.feedback.show("Pane is no longer available.", cx);
                }
            }
        }
    }

    pub(crate) fn panel_key(&mut self, key: &str, w: &Window, cx: &mut Context<Self>) {
        match key {
            "up" => self.panel.navigate(-1),
            "down" => self.panel.navigate(1),
            "escape" => self.panel.focused = false,
            "enter" | "space" => {
                if let Some(target) = self.panel.selected_target() {
                    self.press_panel(target, w, cx);
                }
            }
            _ => (),
        }

        cx.notify();
    }
}
