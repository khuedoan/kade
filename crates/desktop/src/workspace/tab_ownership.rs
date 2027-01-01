use super::{MAX_LOCAL_TABS, TabView, WorkspaceView};
use crate::actions::TabMark;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::{ClosingPane, InputState};
use crate::window::overlay::Overlay;
use gpui::Context;
use kade_client::PaneId;
use kade_client::session::structure::{LaunchDirectory, LaunchTarget};
use kade_client::terminal::viewer::ViewerPlan;
use kade_client::workspace::AdmittedLaunch;
use kade_protocol::{SessionId, WindowId};

impl WorkspaceView {
    pub(crate) const fn can_add_tab(&self) -> bool {
        self.tabs.len() < MAX_LOCAL_TABS
    }

    pub(crate) fn apply_tab_mark(&self, tabs: &[WindowId], mark: TabMark) {
        for &id in tabs {
            self.shared.marks.apply(id, mark);
        }
        self.save();
    }

    pub(crate) fn toggle_tabs_mute(&self, tabs: &[WindowId]) {
        let mark = if tabs.iter().any(|&id| !self.marks(id).muted) {
            TabMark::Mute
        } else {
            TabMark::Unmute
        };
        self.apply_tab_mark(tabs, mark);
    }

    pub(crate) fn restore_host_tab_order(&mut self) -> bool {
        self.tabs
            .apply_host_order(self.tab_edits.order(self.catalog.tabs()))
    }

    fn new_tab_view(&self, session: Option<SessionId>) -> TabView {
        let mut tab = TabView::new(self.tabs.default_tab_name());
        tab.session = session;
        tab
    }

    fn attach_new_tab(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        mut tab: TabView,
        pane: PaneId,
        viewer: ViewerPlan,
    ) -> usize {
        self.preferences.sidebar_host_collapsed = false;
        if let Some(id) = &tab.session {
            self.preferences.sidebar_collapsed_sessions.remove(id);
        }
        self.follow_tab_scope(input, tab.session);

        self.start_pane(
            settings,
            pane,
            format!("shell-{}", tab.id),
            "Shell 1".into(),
            viewer,
        );
        tab.layout.add_pane(pane);
        self.tabs.push(tab);
        self.tabs.len() - 1
    }

    pub(crate) fn activate_tab(
        &mut self,
        input: &mut InputState,
        overlay: &mut Overlay,
        index: usize,
    ) {
        let previous = self.layout().focused();
        input.leave_pane(self, overlay, previous);
        self.tabs.select(index);
        if self.active_tab_in_scope() {
            self.shared.marks.apply(self.tabs[index].id, TabMark::Read);
        }
    }

    pub(crate) fn remove_empty_tab(&mut self, id: WindowId) -> bool {
        let Some(index) = self.tabs.position(id) else {
            return false;
        };
        if self.tabs.len() <= 1 || !self.tabs[index].layout.is_empty() {
            return false;
        }

        self.tabs.remove_tab(index);
        true
    }

    pub(crate) fn reconcile_pane_owners(&mut self, input: &mut InputState) -> bool {
        let mut moves = Vec::new();

        for (index, workspace) in self.tabs.iter().enumerate() {
            let owner = workspace.id;
            for id in workspace.layout.pane_ids() {
                let Some(pane) = self.blocks.terminals.get(&id) else {
                    continue;
                };
                let destination = match self.catalog.containing(&pane.resource) {
                    Some(next) if next.id == owner => continue,
                    Some(next) => self.tabs.position(next.id),
                    None if self.catalog.pane(&pane.resource).is_some() => None,
                    None => continue,
                };
                moves.push((index, id, destination));
            }
        }

        for &(index, id, _) in &moves {
            input.cancel_pane_input(self, id);
            self.tabs[index].layout.retain(|pane| pane != id);
        }

        for &(_, id, destination) in &moves {
            if let Some(destination) = destination {
                let target = &mut self.tabs[destination].layout;
                let focused = target.focused();
                target.add_pane(id);
                if let Some(focused) = focused {
                    target.focus_visible_pane(focused);
                }
            } else {
                self.blocks.close(id, None);
            }
        }

        !moves.is_empty()
    }

    pub(crate) fn prune_unhosted_empty_tabs(&mut self) -> (bool, Option<usize>) {
        let mut removed = false;
        let mut selected = false;
        for index in (0..self.tabs.len()).rev() {
            let tab = &self.tabs[index];
            if !tab.layout.is_empty() || self.catalog.tab(tab.id).is_some() {
                continue;
            }

            self.catalog.forget_tab(tab.id);
            removed = true;
            if self.tabs.len() == 1 {
                self.tabs[index].session = None;
                break;
            }

            selected |= self.tabs.remove_tab(index).is_some();
        }

        (removed, selected.then(|| self.tabs.active()))
    }

    pub(super) fn finish_block_close(&mut self, index: usize) -> Option<usize> {
        if !self.tabs[index].layout.is_empty() {
            return None;
        }
        self.catalog.forget_tab(self.tabs[index].id);
        if self.tabs.len() == 1 {
            self.tabs[index].session = None;
            return None;
        }
        let active = self.tabs.remove_tab(index)?;
        Some(if self.active_tab_in_scope() {
            active
        } else {
            self.tabs
                .iter()
                .position(|tab| self.tab_in_scope(tab))
                .unwrap_or(active)
        })
    }

    pub(crate) fn prune_terminal(
        &mut self,
        input: &mut InputState,
        overlay: &mut Overlay,
        id: PaneId,
    ) -> Option<PrunedTerminal> {
        self.remove_terminal(input, overlay, id, TerminalRemoval::Exited)
    }

    pub(super) fn remove_terminal(
        &mut self,
        input: &mut InputState,
        overlay: &mut Overlay,
        id: PaneId,
        reason: TerminalRemoval,
    ) -> Option<PrunedTerminal> {
        if !self.blocks.terminals.contains_key(&id) {
            return None;
        }
        let was_focused = self.layout().focused() == Some(id);
        let owner = self.tabs.containing(id);
        let layout = owner.map(|index| &mut self.tabs[index].layout);
        let super::Content::Terminal(pane) = self.blocks.close(id, layout)? else {
            unreachable!("checked terminal")
        };
        if matches!(reason, TerminalRemoval::Exited)
            && let Some(process) = pane.process
        {
            self.catalog.exited(process);
        }

        let closing = input
            .keyboard
            .closing
            .take_if(|pending| pending.origin == Some(id));
        input.cancel_pane_input(self, id);
        if was_focused {
            input.leave_pane(self, overlay, Some(id));
        }

        let selected = owner
            .filter(|&index| {
                matches!(reason, TerminalRemoval::Exited)
                    || self.catalog.tab(self.tabs[index].id).is_none()
            })
            .and_then(|index| self.finish_block_close(index));

        Some(PrunedTerminal {
            was_focused,
            selected,
            closing,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum TerminalRemoval {
    Exited,
    LaunchFailed,
}

pub(crate) struct PrunedTerminal {
    pub(crate) was_focused: bool,
    pub(crate) selected: Option<usize>,
    pub(crate) closing: Option<ClosingPane>,
}

impl Desktop {
    pub(crate) fn new_tab_in(
        &mut self,
        cwd: Option<String>,
        session: Option<SessionId>,
        cx: &Context<Self>,
    ) -> bool {
        if !self.workspace.catalog.connected() {
            self.feedback.defer("Reconnect to the host to open a tab.");
            return false;
        }

        let directory = match cwd {
            Some(path) => LaunchDirectory::Path(path),
            None => self
                .workspace
                .focused_pane()
                .filter(|_| self.workspace.current_session() == session)
                .and_then(|id| self.workspace.blocks.terminals[&id].process)
                .map_or(LaunchDirectory::Default, LaunchDirectory::Inherit),
        };

        let tab = self.workspace.new_tab_view(session);
        let id = tab.id;

        let target = LaunchTarget::Window {
            session: session.into(),
            directory,
        };
        let (pane, AdmittedLaunch { worker, submission }) =
            match self.workspace.admit_launch(id, target) {
                Ok(launch) => launch,
                Err(error) => {
                    self.feedback.defer(error.to_string());
                    return false;
                }
            };

        let index = self.workspace.attach_new_tab(
            &self.settings,
            &mut self.input,
            tab,
            pane,
            ViewerPlan::Managed(worker),
        );
        self.show_tab(index, cx);
        self.start_submission(submission);
        self.workspace.save();
        true
    }
}
