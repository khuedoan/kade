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
    pub(crate) fn open_selected_tab(&mut self, target: TabSelection, cx: &Context<Self>) {
        self.sidebar.compact_open = false;
        match target {
            TabSelection::Attached(index) => self.select_tab(index, cx),
            TabSelection::Hosted(id) => {
                let entry = self
                    .workspace
                    .catalog()
                    .tab(id)
                    .expect("resolved hosted tab")
                    .clone();
                self.workspace
                    .follow_tab_scope(&mut self.input, entry.session);
                self.open_shared_tab(entry, None, cx);
                self.workspace.save();
            }
        }
    }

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

    pub(crate) fn open_tab_window_by_id(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let Some(entry) = self.workspace.catalog().tab(id) else {
            self.show_host_error(
                "This tab is no longer open on the host.".into(),
                ErrorDisplay::Notice,
                cx,
            );
            return;
        };
        Self::open_view(WindowSpec::for_tab(&self.workspace, id, entry.session), cx);
    }

    pub(crate) fn show_tab(&mut self, index: usize, cx: &Context<Self>) {
        self.activate_tab(index);
        if self
            .workspace
            .catalog()
            .live()
            .is_some_and(|catalog| !catalog.file_windows.is_empty())
        {
            Self::on_ready(cx, async {}, |app, (), cx| {
                app.sync_file_windows(cx);
            })
            .detach();
        }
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

    pub(crate) fn new_tab(&mut self, cwd: Option<String>, cx: &Context<Self>) {
        let session = self.workspace.current_session();
        self.new_tab_in(cwd, session, cx);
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

    pub(crate) fn can_remove_tab(&self) -> bool {
        self.tabs().len() > 1 && self.layout().is_empty()
    }

    pub(crate) fn tab_to_mark(&self, target: Option<WindowId>, mark: TabMark) -> Option<WindowId> {
        let id = match target {
            Some(id) => {
                self.tab_selection(id)?;
                id
            }
            None => self
                .active_tab_in_scope()
                .then_some(self.tabs().current().id)?,
        };
        TabMark::choices(self.marks(id))
            .contains(&mark)
            .then_some(id)
    }
}

impl Overlay {
    pub(crate) fn open_tab_actions(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        target: impl Into<MenuTab>,
        anchor: Point<Pixels>,
    ) {
        self.open_palette(
            workspace,
            input,
            Palette {
                page: Page::TabActions {
                    target: target.into(),
                    anchor,
                },
                ..Palette::default()
            },
        );
    }
}
