//! Authorize host commands and direct them to the window that owns the subscription.

mod open;

use crate::actions::{Command, PaneTarget};
use crate::settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use anyhow::{Result, ensure};
use gpui::{App, Context, Entity, Window};
use kade_client::PaneId;
use kade_client::control::{Delivery, Registration, Request};
use kade_config::commands::{Invocation, Origin};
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

    #[cfg(all(test, feature = "visual-tests"))]
    pub(crate) fn follow_scene_host_events(&mut self, workspace: &WorkspaceView) {
        assert!(
            !workspace.view().native_io(),
            "host event simulation requires a scene"
        );
        self.owns_host_events = true;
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

    pub(crate) fn new(owns_host_events: bool, w: &Window, cx: &Context<Desktop>) -> Self {
        let (tx, rx) = async_channel::bounded::<Delivery>(1);

        cx.spawn_in(w, async move |view, cx| {
            while let Ok(call) = rx.recv().await {
                let result = cx.update(|w, cx| {
                    view.update(cx, |app, cx| {
                        let Some((request, reply)) =
                            call.accept(app.client_control.registration.as_ref())
                        else {
                            return;
                        };
                        reply.finish(app.handle_request(request, w, cx));
                    })
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            tx,
            registration: None,
            owns_host_events,
        }
    }
}

impl Desktop {
    fn handle_request(
        &mut self,
        request: Request,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self
            .overlay
            .palette
            .as_ref()
            .and_then(|p| p.script_prompt())
            .is_some_and(|script| script.reply.is_closed())
        {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        }
        ensure!(
            self.machines.is_visible_host(cx),
            "Select this host in Kade before requesting desktop control"
        );

        match request {
            Request::Action(request) => self.client_request(request, w, cx),
            Request::Prompt(prompt, reply) => self.script_prompt(prompt, reply, cx),
        }
    }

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

    pub(crate) fn client_request(
        &mut self,
        request: ClientAction,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        use anyhow::Context as _;

        self.input.check_control(&self.overlay)?;
        let command = match request {
            ClientAction::Do { name } => {
                allowed_command(&name).context("Unknown or disallowed desktop command")?
            }
            ClientAction::FocusBlock { block } => {
                let pane = self
                    .workspace
                    .catalog()
                    .live_block(block)
                    .context("Unknown block")?;
                ensure!(
                    self.workspace.catalog().containing(pane.name).is_some(),
                    "Place the block in a window before focusing it"
                );
                Command::FocusPane(PaneTarget::Host(pane.process))
            }
            ClientAction::FocusWindow { id } => Command::OpenTab(id),
            ClientAction::OpenFile { path } => {
                ensure!(
                    path.starts_with('/') && !path.chars().any(char::is_control),
                    "Expected an absolute host file path"
                );
                Command::PreviewHostFile(path.into())
            }
            ClientAction::OpenUrl { url } => {
                return self.workspace.open_browser_link(&url, cx);
            }
        };

        if let Command::OpenTab(id) = command {
            ensure!(
                self.workspace.catalog().tab(id).is_some() && self.workspace.can_open_tab(id),
                "Host tab is unavailable"
            );
        }
        if let Command::BrowseSession(id) = command {
            ensure!(
                self.workspace.catalog().session_name(id).is_some(),
                "Host session is unavailable"
            );
        }
        ensure!(
            self.try_run_from_host(&command, w, cx),
            "Command unavailable in this window"
        );
        Ok(())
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

pub(crate) fn allowed_command(id: &str) -> Option<Command> {
    Invocation::parse(id)
        .filter(|action| action.allows(Origin::Client))
        .map(Command::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_commands_cannot_paste_or_cross_hosts() {
        assert!(allowed_command("sidebar.toggle").is_some());

        for name in ["terminal.paste", "history.back", "host.add", "block.close"] {
            assert!(allowed_command(name).is_none());
        }
    }
}
