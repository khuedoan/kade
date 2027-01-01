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
use kade_client::PaneId;
use kade_client::workspace::directory_detail;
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

    pub(crate) fn tab_items<'a>(
        &'a self,
        query: &str,
        other: &'a [TabHost],
        scope: Option<SessionId>,
        cx: &'a App,
    ) -> PaletteItems<'a> {
        let mut items = self
            .workspace
            .local_tab_items(&self.settings, query, scope, None);
        if scope.is_some() {
            return items;
        }

        for host in other {
            let Some(view) = self.machines.host_view(host.view, cx) else {
                continue;
            };
            let app = view.read(cx);
            for tab in app.workspace.listed_tabs(&app.settings, None) {
                if actions::matches_query(query, [tab.label, &host.host, &host.location]) {
                    let command = Command::OpenHostTab {
                        host: host.view,
                        target: tab.target,
                    };
                    items.push((command, tab.label, &host.host));
                }
            }
        }
        items
    }

    pub(crate) fn open_host_tab(
        &mut self,
        view: HostViewId,
        target: WindowId,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sidebar.compact_open = false;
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

    pub(crate) fn local_tab_items<'a>(
        &'a self,
        settings: &Settings,
        query: &str,
        scope: Option<SessionId>,
        moving: Option<PaneId>,
    ) -> PaletteItems<'a> {
        let mut items = Vec::new();

        for row in self.listed_tabs(settings, scope) {
            let session = row.session.and_then(|id| self.catalog().session_name(id));
            let directory = directory_detail(row.label, row.directory);
            if !actions::matches_query(
                query,
                [
                    row.label,
                    row.name,
                    session.unwrap_or_default(),
                    directory.unwrap_or_default(),
                ],
            ) {
                continue;
            }

            let target = row.target;
            let command = match moving {
                Some(source) if self.resolve_pane_move(source, target).is_some() => {
                    Command::MovePane { source, target }
                }
                Some(_) => continue,
                None => Command::OpenTab(target),
            };

            let hint = match row.index {
                None => "On host",
                Some(index) if index == self.tabs().active() => "Current",
                _ => "",
            };
            items.push((command, row.label, session.or(directory).unwrap_or(hint)));
        }

        items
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

impl MenuTab {
    pub(crate) fn owner<'a>(self, menu: &'a Desktop, cx: &'a App) -> Option<&'a Desktop> {
        let owner = match self.other_host {
            Some(host) => menu.machines.host_view(host, cx)?.read(cx),
            None => menu,
        };
        owner.workspace.tab_selection(self.id)?;
        Some(owner)
    }

    fn command(self, action: TabAction) -> Command {
        self.other_host.map_or_else(
            || action.command(self.id),
            |host| Command::OtherHostTab {
                host,
                target: self.id,
                action,
            },
        )
    }

    pub(super) fn close(self, app: &mut Desktop, w: &Window, cx: &mut Context<Desktop>) {
        if self
            .owner(app, cx)
            .is_some_and(|owner| owner.workspace.can_close_tab(self.id))
        {
            app.run(&self.command(TabAction::Close), w, cx);
        }
    }

    pub(crate) fn actions(self, menu: &Desktop, cx: &App) -> PaletteItems<'static> {
        let Some(owner) = self.owner(menu, cx) else {
            return Vec::new();
        };
        let view = &owner.workspace;
        let target = self.id;
        let mut actions = Vec::new();
        if let Some(view) = self.other_host {
            actions.push((Command::OpenHostTab { host: view, target }, "Open tab", ""));
        } else if target != view.tabs().current().id {
            actions.push((Command::OpenTab(target), "Open tab", ""));
        }
        if view.catalog().live_window(target).is_some() {
            actions.push((self.command(TabAction::Rename), "Rename tab", ""));
        }

        if view.can_assign_session(&SessionTabs::Marked(vec![target])) {
            actions.push((
                self.command(TabAction::MoveToSession),
                "Move to session…",
                "",
            ));
        }

        for mark in TabMark::choices(view.marks(target)) {
            let command = self.command(TabAction::Mark(mark));
            actions.push((command, mark.builtin().label(), ""));
        }

        if view.can_close_tab(target) {
            actions.push((self.command(TabAction::Close), "Close tab", ""));
        }

        actions
    }
}
