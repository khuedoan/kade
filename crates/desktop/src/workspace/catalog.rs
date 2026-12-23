//! Apply a catalog to the panes, tabs and selection in this window.

use crate::actions::Page;
#[cfg(any(test, feature = "scene"))]
use crate::session::Event;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabEdits, View, WorkspaceView};
use gpui::Context;
use kade_client::PaneId;
use kade_client::host::HostSnapshot;
use kade_client::workspace::work::{Finished, Reply};
use kade_client::workspace::{BlockChange, BlockView, SessionChange};
use kade_protocol::SessionId;
use kade_protocol::api::window::{SplitPolicy, WindowView};
use std::sync::Arc;
use std::time::Instant;

impl Desktop {
    pub(crate) fn disconnect_catalog(&mut self) {
        self.cancel_shared_drag();
        self.workspace.disconnect_catalog(&mut self.input);
    }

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

    fn refresh_host_tabs(&mut self, snapshot: &HostSnapshot, cx: &Context<Self>) -> bool {
        let tabs = snapshot.tabs();
        let mut changed = false;
        for entry in tabs {
            changed |= self.workspace.bind_host_tab(entry);
        }
        changed |= self.reconcile_tab_moves(cx);
        changed |= self.workspace.restore_host_tab_order();

        let focus = self.workspace.layout().focused();
        for entry in tabs {
            if let Some(session) = snapshot.session(entry.session)
                && let Some(confirmed) = session.window(entry.id)
                && let Some(visible) = self.workspace.catalog.project_window(confirmed)
            {
                changed |= self.update_hosted_layout(&visible);
            }
        }

        self.workspace
            .reconcile_layout_focus(&mut self.input, &mut self.overlay, focus);
        changed
    }
}

impl WorkspaceView {
    pub(crate) fn complete_host_work(&mut self, reply: Reply) -> Option<Finished> {
        self.catalog.finish(reply, Instant::now())
    }

    #[cfg(any(test, feature = "scene"))]
    pub(crate) fn complete_scene_work(&mut self, event: Event) -> Option<Finished> {
        Some(match event {
            Event::Structure(reply) => Finished::Structure(self.catalog.complete(reply)?),
            #[cfg(test)]
            Event::SessionSaved { request, result }
                if self.catalog.finish_session_save(&request) =>
            {
                Finished::SessionSaved(result)
            }
            #[cfg(test)]
            Event::PaneMoved(request, result) => {
                Finished::MoveReply(self.catalog.complete_move(&request, result)?)
            }
            #[cfg(all(test, feature = "visual-tests"))]
            Event::PaneRenamed(id, request, result)
                if self.panes.get(&id).and_then(|pane| pane.process) == Some(request.process()) =>
            {
                self.catalog.simulate_rename(&self.host, &request, result)?
            }
            #[cfg(test)]
            Event::CatalogRejected(edit, error) if self.catalog.reject_catalog_edit(&edit) => {
                Finished::Catalog(Err(error))
            }
            #[cfg(test)]
            Event::Close(run, outcome) => {
                Finished::Closed(self.catalog.complete_close(run, outcome, Instant::now())?)
            }
            #[cfg(test)]
            Event::UndoFinished(request, result) => Finished::Undone(self.catalog.complete_undo(
                &request,
                result,
                Instant::now(),
            )?),
            _ => return None,
        })
    }

    fn disconnect_catalog(&mut self, input: &mut InputState) {
        self.tab_edits = TabEdits::default();
        self.restore_host_tab_order();
        self.catalog.disconnect();
        input.cancel_startup_input();
        self.opening_session = None;
        self.interrupt_close_input(input);
        input.keyboard.pending_insert = None;
        input.keyboard.pending_paste = None;
        self.undo = None;
        self.host_activity = Arc::default();
    }

    fn reconcile_session(
        &mut self,
        input: &mut InputState,
        overlay: &mut Overlay,
        change: &SessionChange,
    ) {
        if self
            .preferences
            .session_scope
            .is_some_and(|id| change.lost_session(id))
        {
            self.set_session_scope(input, None);
            if let Some(Page::Tabs { session, .. }) =
                overlay.palette.as_mut().map(|palette| &mut palette.page)
            {
                *session = None;
            }
        }
    }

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

    pub(crate) fn unattached_panes(&self) -> impl Iterator<Item = BlockView<'_>> {
        self.catalog.terminals().filter(|pane| {
            self.catalog.connected()
                && self.catalog.containing(pane.name).is_some()
                && !self.panes.values().any(|view| view.resource == pane.name)
        })
    }

    pub(crate) fn active_editor(&self) -> Option<&WindowView> {
        self.catalog.live_window(self.tabs.current().id)
    }
}
