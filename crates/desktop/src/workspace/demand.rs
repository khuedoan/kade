//! Reconcile terminal viewers with the tiles actually drawn in this window.
use super::undo::PendingUndo;
use crate::settings::Settings;
use crate::workspace::WorkspaceView;
use kade_client::PaneId;
use kade_client::session::demand::{Request, Retention, ViewTerminal};

impl WorkspaceView {
    pub(crate) fn wake_pane(&mut self, settings: &Settings, id: PaneId) {
        let request = if self.layout().focused() == Some(id) {
            Request::Focus
        } else {
            Request::Show
        };
        self.request_viewer(settings, id, request);
    }

    pub(crate) fn request_viewer(&mut self, settings: &Settings, id: PaneId, request: Request) {
        if let Some(pane) = self.panes.get(&id)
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
}
