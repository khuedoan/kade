//! Apply a catalog to the panes, tabs and selection in this window.

use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabEdits, View, WorkspaceView};
use gpui::Context;
use kade_client::PaneId;
use kade_protocol::SessionId;
use kade_protocol::api::window::{SplitPolicy, WindowView};

impl Desktop {
    pub(super) fn follow_selection(&mut self, previous: Option<SessionId>, cx: &Context<Self>) {
        if self.workspace.undo_holds_input() {
            return;
        }
        let current = self.workspace.tabs.current().id;
        if self.workspace.feed().is_some()
            && !self.workspace.is_selected_view()
            && self.workspace.catalog.tab(current).is_some()
        {
            return;
        }
        if let Some(entry) = self.workspace.catalog.selected_window(
            current,
            self.workspace.preferences.session_scope,
            previous,
        ) && (entry.id != current || self.workspace.layout().is_empty())
        {
            self.show_host_window(entry.clone());
            self.workspace.reattach_closed_panes(&self.settings);
            self.workspace
                .send_terminal_focus(&self.settings, &self.machines, cx);
        }
    }

    pub(super) fn show_host_window(&mut self, entry: WindowView) {
        if let Some(index) = self.load_shared_tab(entry, None) {
            if self.workspace.tabs.active() != index {
                self.activate_tab(index);
            }
            self.workspace.focus_on_input = self.workspace.layout().focused();
            self.sidebar.request_tab_reveal();
        }
    }
}

impl WorkspaceView {
    pub(crate) fn reconcile_layout_focus(
        &mut self,
        input: &mut InputState,
        overlay: &mut Overlay,
        previous: Option<PaneId>,
    ) {
        let next = self.layout().focused();
        if next != previous {
            input.leave_pane(self, overlay, previous);
            self.focus_on_input = next;
        }
    }

    pub(super) fn split_policy(&self, settings: &Settings) -> SplitPolicy {
        self.split_target()
            .and_then(|_| self.catalog.live())
            .map_or_else(
                || settings.config.workspace.split_policy(),
                |catalog| catalog.split_policy,
            )
    }

    pub(crate) fn active_editor(&self) -> Option<&WindowView> {
        self.catalog.live_window(self.tabs.current().id)
    }
}
