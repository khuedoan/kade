use crate::hosts::{HostDeck, HostViewId, Machines};
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::{Context, Window};
use kade_client::PaneId;
use kade_protocol::ProcessRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneFocus {
    id: PaneId,
    scoped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Location {
    host: HostViewId,
    pane: PaneFocus,
}

impl Location {
    fn matches(self, host: HostViewId, pane: PaneId) -> bool {
        self.host == host && self.pane.id == pane
    }
}

#[derive(Default)]
pub(crate) struct FocusHistory {
    entries: Vec<Location>,
    index: usize,
}

impl FocusHistory {
    fn remember(&mut self, location: Location) {
        if let Some(current) = self.entries.get_mut(self.index)
            && current.matches(location.host, location.pane.id)
        {
            *current = location;
            return;
        }

        self.entries.truncate(self.index + 1);
        if self.entries.len() == 64 {
            self.entries.remove(0);
        }

        self.entries.push(location);
        self.index = self.entries.len() - 1;
    }
}

impl Desktop {
    pub(crate) fn focus_host_pane(&mut self, address: ProcessRef, cx: &Context<Self>) {
        if self.workspace.catalog.process_name(address).is_none() {
            return;
        }
        let Some(entry) = self.workspace.catalog.owner(address.block).cloned() else {
            return;
        };
        self.workspace
            .follow_tab_scope(&mut self.input, entry.session);
        self.open_shared_tab(entry, Some(address.block), cx);
        self.workspace.save();
    }

    pub(crate) fn focus_attached_pane(&mut self, id: PaneId, cx: &mut Context<Self>) -> bool {
        self.restore_pane(self.workspace.pane_focus(id), cx)
    }

    pub(crate) fn restore_pane(
        &mut self,
        PaneFocus { id, scoped }: PaneFocus,
        cx: &mut Context<Self>,
    ) -> bool {
        let anchor = self.workspace.file_panes.anchor(id);
        let Some(index) = self.workspace.tabs.containing(anchor) else {
            return false;
        };

        if index == self.workspace.tabs.active() {
            self.focus_id(id, cx);
            if self.workspace.focused_display_pane() != Some(id) {
                return false;
            }
            self.workspace.scope_to_tab(&mut self.input, index, scoped);
        } else {
            if !self.raise_floating_pane(index, anchor) {
                return false;
            }

            self.workspace.scope_to_tab(&mut self.input, index, scoped);
            self.workspace.file_panes.select(anchor, id);
            self.workspace.tabs[index].layout.focus_visible_pane(anchor);
            self.show_tab(index, cx);
            self.publish_selection();
            self.workspace.save();
            cx.notify();
        }

        true
    }
}

impl WorkspaceView {
    pub(crate) fn remember_focus(
        &mut self,
        machines: &Machines,
        w: &Window,
        cx: &mut Context<Desktop>,
    ) {
        let Some(id) = self.focused_display_pane().filter(|_| {
            machines.is_visible_host(cx) && w.is_window_active() && self.active_tab_in_scope()
        }) else {
            self.report_terminal_focus(None);
            return;
        };

        self.report_terminal_focus(self.focused_pane());
        let location = Location {
            host: HostViewId::current(cx),
            pane: self.pane_focus(id),
        };
        machines.update(cx, |hosts, _| {
            hosts.focus_history.remember(location);
        });
    }

    pub(crate) const fn pane_focus(&self, id: PaneId) -> PaneFocus {
        PaneFocus {
            id,
            scoped: self.preferences.session_scope.is_some(),
        }
    }
}
