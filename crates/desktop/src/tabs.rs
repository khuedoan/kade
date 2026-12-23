pub(crate) mod close;
pub(crate) mod drag;
mod labels;
pub(crate) mod list;
pub(crate) mod overview;
mod selection;

use super::window::Desktop;
use crate::actions::{MenuTab, Page, Palette, TabMark};
use crate::components::feedback::ErrorDisplay;
use crate::hosts::WindowSpec;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabView, WorkspaceView};
use gpui::{Context, Pixels, Point};
use kade_client::PaneId;
use kade_protocol::api::window::WindowView;
use kade_protocol::{SessionId, WindowId};

#[derive(Clone, Copy)]
pub(crate) enum TabSelection {
    Attached(usize),
    Hosted(WindowId),
}

impl Desktop {
    pub(crate) fn remove_exited_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.prune_pane(id, cx) {
            self.workspace.save();
        }
    }

    pub(crate) fn prune_pane(&mut self, id: PaneId, cx: &mut Context<Self>) -> bool {
        let Some(removed) = self
            .workspace
            .prune_terminal(&mut self.input, &mut self.overlay, id)
        else {
            return false;
        };

        if let Some(index) = removed.selected {
            self.show_tab(index, cx);
        } else if removed.was_focused {
            self.workspace
                .send_terminal_focus(&self.settings, &self.machines, cx);
        }

        if removed.was_focused {
            self.focus_after_exit(cx);
            if let Some(pending) = removed.closing {
                self.finish_close_input(pending, cx);
            }
        }

        true
    }

    pub(crate) fn select_tab(&mut self, index: usize, cx: &Context<Self>) {
        if index >= self.workspace.tabs().len() {
            return;
        }

        self.sidebar.request_tab_reveal();
        self.workspace.scope_to_tab(
            &mut self.input,
            index,
            self.workspace.preferences().session_scope.is_some(),
        );

        if let Some(entry) = self.workspace.host_tab(index).cloned() {
            self.open_shared_tab(entry, None, cx);
            self.workspace.save();
        } else {
            let changed = index != self.workspace.tabs().active();
            self.show_tab(index, cx);
            if changed {
                self.publish_window();
                self.workspace.save();
            }
        }
    }

    pub(crate) fn show_tab(&mut self, index: usize, cx: &Context<Self>) {
        self.activate_tab(index);
        self.workspace.clear_pending_terminal_focus();
        self.workspace.reattach_closed_panes(&self.settings);
        self.workspace
            .send_terminal_focus(&self.settings, &self.machines, cx);
    }

    pub(crate) fn activate_tab(&mut self, index: usize) {
        self.cancel_pane_drag();
        self.workspace
            .activate_tab(&mut self.input, &mut self.overlay, index);
        self.sidebar.reset_panes();
    }

    /// Open a tab in the session that lost its last one.
    pub(crate) fn replace_empty_tab(&mut self, cx: &Context<Self>) {
        let session = self.workspace.current_session().or_else(|| {
            let sessions = self.workspace.catalog().sessions()?;
            Some(sessions.first()?.id)
        });
        let placeholder = self.workspace.tabs().current().id;
        if self.new_tab_in(None, session, cx) {
            self.workspace.remove_empty_tab(placeholder);
        }
    }
}

impl WorkspaceView {
    pub(crate) fn scope_to_tab(&mut self, input: &mut InputState, index: usize, scoped: bool) {
        let session = self.tab_session(&self.tabs()[index]).filter(|_| scoped);
        self.set_session_scope(input, session);
    }

    pub(crate) fn follow_tab_scope(&mut self, input: &mut InputState, session: Option<SessionId>) {
        if self.preferences().session_scope.is_some() {
            self.set_session_scope(input, session);
        }
    }

    pub(crate) fn host_tab(&self, index: usize) -> Option<&WindowView> {
        self.hosted_entry(self.tabs().get(index)?)
    }

    pub(crate) fn hosted_entry(&self, tab: &TabView) -> Option<&WindowView> {
        self.catalog().tab(tab.id)
    }
}
