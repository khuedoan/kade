use super::{ActivityTooltip, Report};
use crate::activity::ActivityFeed;
use crate::components::chrome;
use crate::components::chrome::ActivityIndicator;
use crate::hosts::HostViewId;
use crate::settings::Settings;
use crate::sidebar::filter::Filters;
use crate::theme::Ui;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::{Context, SharedString, WeakEntity};
use kade_config::ActivityGroup;
use kade_protocol::api::activity::PaneActivity;
use kade_protocol::terminal::Activity;
use std::cmp::Reverse;

impl Desktop {
    pub(crate) fn bell_indicator(&self, ui: Ui, cx: &Context<Self>) -> Option<ActivityIndicator> {
        self.host_views(cx)
            .filter_map(|(_, app)| {
                if !app.settings.config.workspace.tab_indicators {
                    return None;
                }

                let state = app
                    .workspace
                    .host_reports(&app.settings)
                    .map(|row| row.activity)
                    .max()?;
                Some((state, app.settings.tab_activity_indicator(ui, state)?))
            })
            .max_by_key(|(state, _)| *state)
            .map(|(_, indicator)| indicator)
    }

    pub(super) fn activity_reports(
        &self,
        ui: Ui,
        filters: &Filters<HostViewId>,
        cx: &Context<Self>,
    ) -> (Vec<Report>, Option<&'static str>) {
        let mut rows = Vec::new();
        let mut notice = None;

        self.for_each_sidebar_host(cx, |app, window, name, multiple| {
            if !app.workspace.catalog().connected() {
                notice = Some("Host unavailable");
                return;
            }

            match app.workspace.host_activity().feed() {
                ActivityFeed::Unavailable => {
                    notice = Some("Activity unavailable");
                    return;
                }
                ActivityFeed::Waiting => {
                    notice.get_or_insert("Loading activity…");
                    return;
                }
                ActivityFeed::Live => {}
            }
            if let Some(host) = self.machines.host_view(window, cx) {
                let mut reports = app.workspace.activity_for_host(
                    &app.settings,
                    ui,
                    &host.downgrade(),
                    &name.into(),
                );
                reports.retain(|row| filters.shows(row.state));
                if multiple {
                    for report in &mut reports {
                        report.context = report.location.clone().into();
                    }
                }

                if filters.group() == ActivityGroup::Session {
                    reports.sort_by(|left, right| {
                        left.location
                            .cmp(&right.location)
                            .then_with(|| right.state.cmp(&left.state))
                            .then_with(|| right.changed.cmp(&left.changed))
                    });
                }

                rows.extend(reports);
            }
        });

        if filters.group() == ActivityGroup::Priority {
            rows.sort_by_key(|row| Reverse((row.state, row.changed)));
        }

        (rows, notice)
    }
}

impl WorkspaceView {
    fn host_reports(&self, settings: &Settings) -> impl Iterator<Item = &PaneActivity> {
        self.host_activity()
            .reports()
            .map(|entry| &entry.row)
            .filter(move |row| {
                !self.block_muted(row.address.block)
                    && settings
                        .config
                        .workspace
                        .activity_indicator_visible(row.activity)
            })
    }

    pub(super) fn activity_for_host(
        &self,
        settings: &Settings,
        ui: Ui,
        host: &WeakEntity<Desktop>,
        name: &SharedString,
    ) -> Vec<Report> {
        let mut rows = Vec::new();
        let selected = self.focused_pane().and_then(|id| self.panes().get(&id));

        for entry in self.host_activity().reports() {
            let row = &entry.row;
            if self.block_muted(row.address.block)
                || (row.activity != Activity::Idle
                    && !settings
                        .config
                        .workspace
                        .activity_indicator_visible(row.activity))
            {
                continue;
            }
            let session = row.session.as_deref();
            let location =
                session.map_or_else(|| name.to_string(), |session| format!("{name} · {session}"));
            let context = session.map_or_else(|| name.clone(), SharedString::new);

            rows.push(Report {
                hint: ActivityTooltip {
                    host: host.clone(),
                    name: name.clone(),
                    address: row.address,
                },
                title: entry.heading.clone(),
                pane_label: row.title.clone(),
                location,
                context,
                detail: row.summary.clone(),
                state: row.activity,
                changed: entry.changed,
                indicator: settings.tab_activity_indicator(ui, row.activity),
                icon: settings
                    .config
                    .workspace
                    .tab_icons
                    .then(|| chrome::program_icon(row.program_name.as_deref(), &row.title)),
                selected: selected.is_some_and(|current| current.process == Some(row.address)),
            });
        }

        rows
    }
}
