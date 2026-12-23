//! Tabs available from a window.

use super::TabSelection;
use crate::actions::{
    Command, MenuTab, Page, Palette, PaletteItems, SessionTabs, TabAction, TabHost, TabMark,
};
use crate::hosts::HostViewId;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use crate::{actions, connection};
use gpui::{App, Context, Window};
use kade_protocol::api::window::WindowView;
use kade_protocol::{SessionId, WindowId};

#[derive(Clone, Copy)]
pub(crate) struct ListedTab<'tab> {
    pub(crate) target: WindowId,
    pub(crate) label: &'tab str,
    pub(crate) name: &'tab str,
    pub(crate) directory: Option<&'tab str>,
    pub(crate) program: Option<&'tab str>,

    pub(crate) index: Option<usize>,
    pub(crate) hosted: Option<&'tab WindowView>,
    pub(crate) session: Option<SessionId>,
}

impl Desktop {
    pub(crate) fn open_tab_picker(&mut self, notice: Option<String>, cx: &Context<Self>) {
        let session = self.workspace.preferences().session_scope;
        let target = self
            .workspace
            .active_tab_in_scope()
            .then(|| Command::OpenTab(self.workspace.tabs().current().id));
        let palette = Palette {
            notice,
            page: Page::Tabs {
                other: self.other_tab_hosts(cx),
                session,
            },
            target,
            ..Default::default()
        };
        self.overlay
            .open_palette(&mut self.workspace, &mut self.input, palette);
    }

    pub(crate) fn other_tab_hosts(&self, cx: &Context<Self>) -> Vec<TabHost> {
        self.other_hosts(cx)
            .map(|(view, app)| TabHost {
                view,
                host: app.workspace.host_display_name(),
                location: connection::location(app.workspace.host()),
            })
            .collect()
    }

    pub(crate) fn open_host_tab(
        &mut self,
        view: HostViewId,
        target: WindowId,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.focus_in_host(view, w, cx, |app, cx| {
            app.try_run(&Command::OpenTab(target), w, cx)
        }) {
            self.open_tab_picker(Some("Tab is no longer available".into()), cx);
            cx.notify();
            return false;
        }

        cx.notify();
        true
    }
}

impl WorkspaceView {
    pub(super) fn listed_ids(
        &self,
        scope: Option<SessionId>,
    ) -> impl Iterator<Item = WindowId> + Clone {
        let connected = self.catalog().connected();
        let hosted = self.displayed_tabs().filter_map(move |tab| {
            let visible = scope.is_none_or(|id| tab.session == Some(id))
                && if connected {
                    self.can_open_tab(tab.id)
                } else {
                    self.tabs().position(tab.id).is_some()
                };
            visible.then_some(tab.id)
        });
        let opening = self.tabs().iter().filter_map(move |tab| {
            (self.catalog().tab(tab.id).is_none() && scope.is_none_or(|id| tab.session == Some(id)))
                .then_some(tab.id)
        });
        hosted.chain(opening)
    }

    pub(crate) fn listed_tabs(
        &self,
        settings: &Settings,
        scope: Option<SessionId>,
    ) -> Vec<ListedTab<'_>> {
        self.listed_ids(scope)
            .filter_map(|id| self.listed_tab(settings, id))
            .collect()
    }

    pub(super) fn listed_tab(
        &self,
        settings: &Settings,
        target: WindowId,
    ) -> Option<ListedTab<'_>> {
        let index = self.tabs().position(target);
        let hosted = self.catalog().tab(target);
        let (display, session) = if let Some(entry) = hosted {
            (
                self.hosted_presentation(settings, entry, index),
                entry.session,
            )
        } else {
            let tab = self.tabs().get(index?)?;
            (self.tab_presentation(settings, tab), tab.session)
        };
        Some(ListedTab {
            target,
            label: display.label,
            name: display.name,
            directory: display.directory,
            program: display.program,
            index,
            hosted,
            session,
        })
    }

    pub(crate) fn listed_target(
        &self,
        position: impl FnOnce(Option<usize>) -> Option<usize>,
    ) -> Option<WindowId> {
        let mut tabs = self.listed_ids(self.preferences().session_scope);
        let current = tabs.clone().position(|id| id == self.tabs().current().id);
        tabs.nth(position(current)?)
    }

    pub(crate) fn tab_action_label(&self, settings: &Settings, target: WindowId) -> Option<&str> {
        Some(match self.tab_selection(target)? {
            TabSelection::Attached(index) => self.tab_label(settings, &self.tabs()[index]),
            TabSelection::Hosted(id) => self.hosted_tab_label(settings, self.catalog().tab(id)?),
        })
    }

    pub(crate) fn tab_selection(&self, target: WindowId) -> Option<TabSelection> {
        if let Some(index) = self.tabs().position(target) {
            return Some(TabSelection::Attached(index));
        }
        (self.catalog().connected()
            && self.can_open_tab(target)
            && self.catalog().tab(target).is_some())
        .then_some(TabSelection::Hosted(target))
    }
}
