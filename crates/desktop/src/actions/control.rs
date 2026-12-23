//! Authorize host commands and direct them to the window that owns the subscription.

mod open;

use crate::workspace::WorkspaceView;
use gpui::{App, Context, Entity, Window};
use kade_client::PaneId;
use kade_client::control::{Delivery, Registration, Request};
use kade_protocol::api::client::{ClientAction, Interaction, InteractionKind};

pub(crate) struct Control {
    tx: async_channel::Sender<Delivery>,
    registration: Option<Registration>,
    /// This view answers for its host. Other views of the same host stay quiet.
    owns_host_events: bool,
}

impl Control {
    pub(crate) const fn owns_host_events(&self) -> bool {
        self.owns_host_events
    }

    pub(crate) fn report_interaction(
        &mut self,
        workspace: &WorkspaceView,
        pane: PaneId,
        kind: InteractionKind,
    ) {
        let Some(registration) = &mut self.registration else {
            return;
        };
        let Some(pane) = workspace.panes().get(&pane) else {
            return;
        };
        let Some(process) = pane.process else {
            return;
        };
        registration.report(Interaction {
            process,
            pane: pane.resource.clone(),
            kind,
        });
    }

    pub(crate) fn copy_terminal_text(
        &mut self,
        workspace: &WorkspaceView,
        pane: PaneId,
        text: String,
        cx: &App,
    ) {
        self.report_interaction(workspace, pane, InteractionKind::ClipboardCopy);
        workspace.view().write_clipboard(text, cx);
    }
}
