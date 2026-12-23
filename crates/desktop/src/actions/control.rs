//! Authorize host commands and direct them to the window that owns the subscription.

mod open;

use crate::settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use anyhow::{Result, ensure};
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

impl Desktop {
    pub(crate) fn transfer_host_events(&mut self, next: Entity<Self>, cx: &mut App) {
        self.client_control.owns_host_events = false;
        let registration = self.client_control.registration.take();
        let notices = self.program_notices.clone();
        cx.defer(move |cx| {
            next.update(cx, |app, cx| {
                app.client_control.owns_host_events = true;
                app.program_notices = notices;
                if settings::startup_error(cx).is_some() {
                    return;
                }

                if let Some(reg) = registration {
                    reg.retarget(app.client_control.tx.clone());
                    app.client_control.registration = Some(reg);
                }

                app.configure_client_control(cx);
            });
        });
    }

    pub(crate) fn stop_client_control(&mut self, cx: &mut App) {
        self.client_control.registration = None;

        if self
            .overlay
            .palette
            .as_ref()
            .is_some_and(|p| p.script_prompt().is_some())
        {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        }

        self.workspace.stop_automatic_forwards(cx);
    }

    pub(crate) fn configure_client_control(&mut self, cx: &mut App) {
        if !self.client_control.owns_host_events {
            return;
        }
        let key = self.workspace.host().identity();

        let report = self.settings.config.workspace.report_interactions;
        let name = self
            .settings
            .config
            .workspace
            .client_control
            .get(key)
            .cloned();
        if self
            .client_control
            .registration
            .as_ref()
            .is_some_and(|reg| reg.matches(name.as_deref(), report))
        {
            return;
        }

        if self.client_control.registration.is_some() {
            self.stop_client_control(cx);
        }
        let Some(name) = name else { return };

        self.client_control.registration = Some(Registration::start(
            self.workspace.host().clone(),
            name,
            report,
            self.client_control.tx.clone(),
        ));
    }
}

impl WorkspaceView {
    pub(crate) fn open_browser_link(&self, url: &str, cx: &mut Context<Desktop>) -> Result<()> {
        let target = open::browser_url(url, self.host().is_remote(), |port, fixed| {
            self.forward_browser_port(port, fixed, cx)
        })?;

        cx.open_url(target.as_str());
        Ok(())
    }
}

impl InputState {
    pub(crate) fn check_control(&self, overlay: &Overlay) -> Result<()> {
        ensure!(
            self.keyboard.pending_insert.is_none(),
            "An insertion prompt is open"
        );
        ensure!(
            overlay
                .palette
                .as_ref()
                .is_none_or(|p| p.script_prompt().is_none()),
            "A host script prompt is open"
        );

        Ok(())
    }
}
