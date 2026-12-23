//! Follow activity reports for the open picker and activate a pane on its host.

use crate::hosts::HostViewId;
mod panel;

pub(super) use self::panel::ActivityPanel;
use self::panel::Source;
use super::window::Desktop;
use crate::actions::{Command, Page, Palette, PaneTarget};
use crate::hosts::Machines;
use gpui::{App, Context, ScrollHandle, Window};
pub(super) use kade_client::host::{ActivityFeed, HostActivity};
use kade_protocol::{ProcessRef, SessionId};
use std::sync::Arc;

impl Desktop {
    pub(crate) fn show_project_agents(&mut self, cx: &Context<Self>) {
        if let Some(project) = self.workspace.current_session() {
            self.activity_picker(Some(project), cx);
        }
    }

    pub(crate) fn show_activity(&mut self, cx: &Context<Self>) {
        self.activity_picker(None, cx);
    }

    fn activity_picker(&mut self, project: Option<SessionId>, cx: &Context<Self>) {
        let mut sources = Vec::new();
        self.for_each_labeled_host(cx, |_, host, label, _| {
            if project.is_some() && host != HostViewId::current(cx) {
                return;
            }
            sources.push(Source::pending(host, label));
        });

        if let Some(options) = self.machines.sidebar_options(cx) {
            self.activity.group_by(options.group());
        }
        self.activity.project = project;
        self.activity.replace_sources(sources);
        self.overlay.open_palette(
            &mut self.workspace,
            &mut self.input,
            Palette {
                page: Page::Activity,
                ..Default::default()
            },
        );
    }

    pub(crate) fn sync_activity(&mut self, cx: &Context<Self>) {
        if !matches!(
            self.overlay.palette.as_ref().map(|p| &p.page),
            Some(Page::Activity)
        ) {
            return;
        }

        let sources = self
            .host_views(cx)
            .map(|(host, app)| (host, Arc::clone(app.workspace.host_activity())))
            .collect::<Vec<_>>();
        for (host, activity) in sources {
            self.activity.follow(host, &activity);
        }
    }
}

impl Machines {
    pub(crate) fn activity_sidebar_open(&self, cx: &App) -> bool {
        self.host_state(cx)
            .is_some_and(|hosts| hosts.activity_scroll.is_some())
    }

    pub(crate) fn set_activity_sidebar(&self, visible: bool, cx: &mut Context<Desktop>) {
        if self.activity_sidebar_open(cx) != visible {
            self.update(cx, |hosts, cx| {
                hosts.activity_scroll = visible.then(ScrollHandle::new);
                cx.notify();
            });
        }
    }
}
