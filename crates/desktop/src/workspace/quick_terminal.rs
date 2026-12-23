use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use crate::workspace::focus_history::PaneFocus;
use gpui::Context;
use kade_client::PaneId;
use kade_protocol::SessionId;

pub(crate) struct QuickTerminal {
    pane: PaneId,
    previous: ReturnTo,
}

#[derive(Clone, Copy)]
enum ReturnTo {
    Pane(Option<PaneFocus>),
    EmptySession(SessionId),
}

impl Desktop {
    pub(crate) fn toggle_quick_terminal(&mut self, cx: &mut Context<Self>) {
        let current = self.workspace.layout().focused();
        if let Some(quick) = &self.workspace.quick_terminal
            && self.workspace.quick_terminal_active()
        {
            self.hide_quick_terminal(quick.previous, cx);
            return;
        }

        let previous = current.map(|id| self.workspace.pane_focus(id));
        let empty = self
            .workspace
            .preferences
            .session_scope
            .filter(|_| !self.workspace.active_tab_in_scope());

        let previous = if let Some(pane) = self
            .workspace
            .quick_terminal
            .as_ref()
            .map(|quick| quick.pane)
            && self.focus_attached_pane(pane, cx)
        {
            empty.map_or(ReturnTo::Pane(previous), ReturnTo::EmptySession)
        } else {
            if !self.workspace.can_add_tab() {
                self.feedback
                    .show("Close a tab to open a quick terminal.", cx);
                return;
            }
            if !self.workspace.catalog.connected() {
                self.feedback
                    .show("Reconnect to the host to open a quick terminal.", cx);
                return;
            }

            if !self.new_tab_in(None, self.workspace.current_session(), cx) {
                return;
            }
            ReturnTo::Pane(previous)
        };

        self.workspace.quick_terminal = self
            .workspace
            .layout()
            .focused()
            .map(|pane| QuickTerminal { pane, previous });
    }

    fn hide_quick_terminal(&mut self, previous: ReturnTo, cx: &mut Context<Self>) {
        match previous {
            ReturnTo::Pane(Some(pane)) if self.restore_pane(pane, cx) => return,
            ReturnTo::EmptySession(id) if self.workspace.catalog.session_name(id).is_some() => {
                self.browse_session(id, cx);
                return;
            }
            _ => {}
        }

        if let Some(index) =
            (0..self.workspace.tabs.len()).find(|&i| i != self.workspace.tabs.active())
        {
            self.select_tab(index, cx);
        } else {
            self.workspace.quick_terminal = None;
            self.feedback
                .show("This is the only tab left. It is now a regular tab.", cx);
        }
    }
}

impl WorkspaceView {
    pub(crate) fn quick_terminal_active(&self) -> bool {
        self.quick_terminal.as_ref().is_some_and(|quick| {
            self.active_tab_in_scope() && self.layout().focused() == Some(quick.pane)
        })
    }
}
