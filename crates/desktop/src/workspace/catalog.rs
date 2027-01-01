//! Apply a catalog to the panes, tabs and selection in this window.

#[cfg(test)]
mod tests;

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
use kade_client::terminal::ScreenStatus;
use kade_client::workspace::work::{Finished, Reply};
use kade_client::workspace::{BlockChange, BlockView, SessionChange};
use kade_protocol::api::window::{SplitPolicy, WindowView};
use kade_protocol::{BlockId, SessionId};
use std::sync::Arc;
use std::time::Instant;

impl Desktop {
    pub(crate) fn disconnect_catalog(&mut self) {
        self.cancel_shared_drag();
        self.workspace.disconnect_catalog(&mut self.input);
    }

    pub(crate) fn apply_catalog(&mut self, snapshot: &Arc<HostSnapshot>, cx: &mut Context<Self>) {
        let previous_session = self.workspace.current_session();
        let previous_tab = self.workspace.tabs.current().id;
        let tab_edit_changed = self
            .workspace
            .tab_edits
            .changed(&self.workspace.catalog, snapshot);
        let Some(change) = self.workspace.catalog.update(snapshot) else {
            return;
        };
        if let Some(name) = self.workspace.catalog.reported_host() {
            self.workspace.record_host_name(name.to_owned(), cx);
        }

        let labels = self.workspace.catalog.take_label_changes();
        if change.restarted() {
            self.workspace.file_sync.restart();
            self.input.cancel_startup_input();
            self.workspace.tab_edits = TabEdits::default();
            self.workspace.opening_session = None;
            self.workspace.undo = None;

            if labels.interrupted {
                self.feedback
                    .show("The host restarted. Check the pane name.", cx);
            }

            self.workspace.interrupt_close_input(&mut self.input);
        }

        self.workspace
            .observe_tab_edits(&mut self.feedback, tab_edit_changed);
        let panes_changed = self.refresh_catalog_panes(&change, cx) || labels.changed;
        let changed = self.refresh_host_tabs(snapshot, cx);
        self.workspace
            .reconcile_session(&mut self.input, &mut self.overlay, &change);

        if self
            .workspace
            .catalog
            .take_session_change(Some(self.workspace.tabs.current().id))
        {
            self.workspace
                .follow_tab_scope(&mut self.input, self.workspace.current_tab_session());
            self.publish_window();
        }

        if let View::OpeningTab(id) = &self.workspace.view {
            let entry = self.workspace.catalog.tab(*id).cloned();
            self.workspace.view = View::Window;
            if let Some(entry) = entry {
                self.workspace
                    .follow_tab_scope(&mut self.input, entry.session);
                self.show_host_window(entry, None);
            } else {
                self.follow_selection(previous_session, cx);
                self.feedback
                    .show("This tab is no longer open on the host.", cx);
            }
        } else if self.workspace.is_selected_view()
            && let Some(entry) = self
                .workspace
                .catalog
                .requested_focus(&change, self.workspace.tabs.current().id)
                .cloned()
        {
            self.workspace
                .follow_tab_scope(&mut self.input, entry.session);
            let requested = entry
                .focused_index()
                .map(|index| entry.layout.blocks[index]);
            self.show_host_window(entry, requested);
        } else {
            self.follow_selection(previous_session, cx);
        }

        self.sync_file_windows(cx);
        self.finish_undo(cx);

        if change.reconnected() || change.restarted() {
            self.workspace.reattach_closed_panes(&self.settings);
            for id in self.workspace.catalog.visible_viewers().to_vec() {
                self.workspace.wake_pane(&self.settings, id);
            }
        }

        if changed
            || panes_changed
            || change.regrouped()
            || change.reconnected()
            || previous_tab != self.workspace.tabs.current().id
        {
            self.workspace.save();
        }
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
            self.show_host_window(entry.clone(), None);
            self.workspace.reattach_closed_panes(&self.settings);
            self.workspace
                .send_terminal_focus(&self.settings, &self.machines, cx);
        }
    }

    pub(super) fn show_host_window(&mut self, entry: WindowView, requested: Option<BlockId>) {
        if let Some(index) = self.load_shared_tab(entry, requested) {
            if self.workspace.tabs.active() != index {
                self.activate_tab(index);
            }
            self.workspace.focus_on_input = self.workspace.layout().focused();
            self.sidebar.request_tab_reveal();
        }
    }

    fn refresh_catalog_panes(&mut self, change: &SessionChange, cx: &mut Context<Self>) -> bool {
        let mut removed = Vec::new();
        let mut restarted = Vec::new();
        for (&id, pane) in &mut self.workspace.blocks.terminals {
            match change.block(&pane.resource, pane.process, || {
                self.workspace
                    .tabs
                    .containing(id)
                    .is_some_and(|i| self.workspace.catalog.opening(self.workspace.tabs[i].id))
            }) {
                BlockChange::Present(_) => {
                    if pane
                        .tx
                        .as_ref()
                        .is_some_and(|input| input.viewer().active_pane().is_none())
                    {
                        restarted.push(id);
                    }
                }
                BlockChange::Restarted(_) => {
                    if !matches!(pane.status, ScreenStatus::Dormant) {
                        restarted.push(id);
                    }
                }
                BlockChange::Removed => removed.push(id),
                BlockChange::Pending => {}
            }
        }

        for id in restarted {
            self.workspace
                .interrupt_pane(&mut self.input, id, ScreenStatus::Disconnected);
        }
        let focused = self.workspace.layout().focused();
        removed.sort_by_key(|&id| Some(id) == focused);
        for &id in &removed {
            self.prune_pane(id, cx);
        }

        !removed.is_empty()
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
                if self.blocks.terminals.get(&id).and_then(|pane| pane.process)
                    == Some(request.process()) =>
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
                && !self
                    .blocks
                    .terminals
                    .values()
                    .any(|view| view.resource == pane.name)
        })
    }

    pub(crate) fn active_editor(&self) -> Option<&WindowView> {
        self.catalog.live_window(self.tabs.current().id)
    }
}
