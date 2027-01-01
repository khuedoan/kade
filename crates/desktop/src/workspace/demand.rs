//! Reconcile terminal viewers with the tiles actually drawn in this window.
use super::undo::PendingUndo;
use crate::settings::Settings;
use crate::window::input::InputState;
use crate::workspace::WorkspaceView;
use kade_client::PaneId;
use kade_client::session::demand::{Request, Retention, ViewTerminal};
use kade_client::terminal::ScreenStatus as Status;
use std::iter;

impl WorkspaceView {
    pub(crate) fn interrupt_pane(&mut self, input: &mut InputState, id: PaneId, status: Status) {
        self.reported_focus.take_if(|focused| *focused == id);
        input.cancel_pane_input(self, id);

        if let Some(pane) = self.blocks.terminals.get_mut(&id) {
            if let Some(terminal) = pane.screen_mut() {
                terminal.cancel_deferred_copy();
            }
            if let Some(tx) = &mut pane.tx {
                pane.input_paused |= tx.interrupt();
            }

            if status.is_closed() {
                pane.tx = None;
            }

            pane.reported_activity = None;
            pane.status = status;
        }
    }

    pub(super) fn show_terminals(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        tiles: impl Iterator<Item = PaneId> + Clone,
    ) {
        let visible = tiles.filter(|id| self.blocks.terminals.contains_key(id));
        let changed = self.catalog.show_viewers(visible);
        for id in self.catalog.visible_viewers().to_vec() {
            self.wake_pane(settings, id);
        }
        if changed {
            self.release_idle_terminals(input);
        }
    }

    pub(crate) fn hide_terminals(&mut self, input: &mut InputState) {
        let _changed = self.catalog.show_viewers(iter::empty());
        self.release_idle_terminals(input);
    }

    pub(crate) fn release_idle_terminals(&mut self, input: &mut InputState) {
        if !self.view.native_io() {
            return;
        }
        let restoring = match &self.undo {
            Some(PendingUndo::Attaching { tab, .. }) => self
                .tabs
                .position(*tab)
                .map(|index| &self.tabs[index].layout),
            _ => None,
        };
        let expired = self
            .blocks
            .terminals
            .iter()
            .filter_map(|(&id, pane)| {
                self.catalog
                    .release_viewer(Retention {
                        pane: id,
                        process: pane.process,
                        status: &pane.status,
                        input: pane.tx.as_ref(),
                        restoring: restoring.is_some_and(|layout| layout.contains(id)),
                    })
                    .then_some(id)
            })
            .collect::<Vec<_>>();
        for id in expired {
            self.reported_focus.take_if(|focused| *focused == id);
            input.cancel_pane_input(self, id);
            let pane = self
                .blocks
                .terminals
                .get_mut(&id)
                .expect("inactive terminal");
            pane.tx = None;
            pane.terminal = None;
            pane.terminal_bounds.set(None);
            pane.control = None;
            pane.status = Status::Dormant;
            pane.reported_activity = None;
        }
    }

    pub(crate) fn wake_pane(&mut self, settings: &Settings, id: PaneId) {
        let request = if self.layout().focused() == Some(id) {
            Request::Focus
        } else {
            Request::Show
        };
        self.request_viewer(settings, id, request);
    }

    pub(crate) fn request_viewer(&mut self, settings: &Settings, id: PaneId, request: Request) {
        if let Some(pane) = self.blocks.terminals.get(&id)
            && pane.tx.is_none()
            && let Some(plan) = self.catalog.viewer_plan(
                ViewTerminal {
                    name: &pane.resource,
                    process: pane.process,
                    status: &pane.status,
                },
                request,
            )
        {
            self.start_viewer(settings, id, plan);
        }
    }

    pub(crate) fn reattach_closed_panes(&mut self, settings: &Settings) {
        for id in self.layout().pane_ids() {
            self.reattach_closed_pane(settings, id);
        }
    }

    pub(crate) fn reattach_closed_pane(&mut self, settings: &Settings, id: PaneId) {
        self.request_viewer(settings, id, Request::Resume);
    }

    pub(crate) fn retry_pane(&mut self, settings: &Settings, id: PaneId) {
        self.request_viewer(settings, id, Request::Retry);
    }
}
