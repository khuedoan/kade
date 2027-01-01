use super::WorkspaceView;
use crate::actions::ClipboardAction;
use crate::components::feedback::ErrorDisplay;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use gpui::Context;
use kade_client::session::demand::Request;
use kade_client::terminal::ScreenStatus as Status;
use kade_client::terminal::viewer::ApplyError;
use kade_client::workspace::work::Work;
use kade_client::{PaneId, Result};
use kade_protocol::api::client::InteractionKind;
use kade_protocol::{ProcessRef, terminal};
use kade_terminal::Update;

impl Desktop {
    pub(crate) fn terminal_disconnected(
        &mut self,
        id: PaneId,
        address: Option<ProcessRef>,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace
            .disconnect_terminal(&mut self.input, &self.settings, id, address)
        {
            self.finish_undo(cx);
        }
    }

    pub(crate) fn apply_terminal(
        &mut self,
        id: PaneId,
        generation: u64,
        event: terminal::Event,
        cx: &mut Context<Self>,
    ) {
        let focused = self.workspace.layout().focused();
        if matches!(event, terminal::Event::Reset) {
            self.input.reset_pane_input(&mut self.workspace, id);
            if let Some(pane) = self.workspace.blocks.terminals.get(&id) {
                pane.terminal_bounds.set(None);
            }
        }

        let Some(pane) = self.workspace.blocks.terminals.get_mut(&id) else {
            return;
        };

        let (Some(tx), Some(terminal)) = (&mut pane.tx, &mut pane.terminal) else {
            return;
        };
        let update = tx.apply(generation, event, |event| terminal.apply(event));
        match update {
            Ok(Update::Program(status)) => {
                pane.reported_activity = status.reported_activity();
                pane.activity_detail = status.activity_detail();
                pane.private_input = status.private_input;
                if let Some(state) = &mut self.input.keyboard.composition {
                    state.observe_mode(id, status.private_input);
                }
            }
            Ok(Update::InputRejected) => self.show_host_error(
                "The terminal could not accept input. Check the pane and try again.".to_owned(),
                ErrorDisplay::Notice,
                cx,
            ),
            Ok(Update::ClipboardWrite(text)) => {
                if self.machines.active_host_window(cx)
                    && self.workspace.focused_pane() == Some(id)
                    && self.accepts_composition(id)
                    && self.workspace.live_input(id)
                {
                    self.workspace.view().write_clipboard(text, cx);
                    self.client_control.report_interaction(
                        &self.workspace,
                        id,
                        InteractionKind::ClipboardCopy,
                    );
                }
            }
            Ok(Update::SizeControl(_) | Update::Paint(_)) => {}
            Ok(Update::Control(state)) => pane.control = Some(state),
            Ok(Update::Ready | Update::ReplayReady) => self.screen_ready(id, cx),
            Ok(Update::HistoryComplete { copy }) => {
                if copy && Some(id) == focused && self.machines.is_visible_host(cx) {
                    self.terminal_clipboard(Some(id), ClipboardAction::Copy, cx);
                }
            }
            Ok(Update::Exited) => self.remove_exited_pane(id, cx),
            Err(ApplyError::Input(error)) => {
                pane.status.sent(Err(error));
            }
            Err(error @ ApplyError::Render(_)) => {
                pane.tx = None;
                pane.status = Status::Closed(error.to_string());
                self.input.cancel_pane_input(&mut self.workspace, id);
                self.finish_undo(cx);
            }
        }
    }

    pub(crate) fn pane_renamed(
        &mut self,
        result: Result<bool>,
        next: Option<Work>,
        cx: &mut Context<Self>,
    ) {
        if let Some(next) = next {
            self.workspace.start(next);
        }
        match result {
            Ok(true) => self.workspace.save(),
            Ok(false) => {}
            Err(error) => self.show_host_error(
                format!("Could not confirm the pane name. {error}"),
                ErrorDisplay::Notice,
                cx,
            ),
        }
    }

    fn screen_ready(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let Some(pane) = self.workspace.blocks.terminals.get_mut(&id) else {
            return;
        };
        let Some(tx) = &mut pane.tx else {
            return;
        };
        let confirmed_process = pane.process;
        let changed = tx
            .process()
            .is_some_and(|process| pane.process.replace(process) != Some(process));
        if matches!(pane.status, Status::Connecting) {
            pane.status = Status::Live;
            if let Some(terminal) = pane.screen_mut() {
                terminal.resend_size();
            }
        }

        if Some(id) == self.workspace.layout().focused() {
            self.workspace
                .send_terminal_focus(&self.settings, &self.machines, cx);
        }

        if changed {
            self.workspace.save();
        }
        self.finish_startup_input(id, confirmed_process, cx);
        self.finish_undo(cx);
        if !self.workspace.catalog.retains_viewer(id)
            && (!self.workspace.layout().contains(id) || !self.machines.is_visible_host(cx))
        {
            self.workspace.release_idle_terminals(&mut self.input);
        }
    }
}

impl WorkspaceView {
    fn disconnect_terminal(
        &mut self,
        input: &mut InputState,
        settings: &Settings,
        id: PaneId,
        address: Option<ProcessRef>,
    ) -> bool {
        let Some(pane) = self.blocks.terminals.get(&id) else {
            return false;
        };
        if let (Some(bound), Some(reported)) = (pane.process, address)
            && bound.block != reported.block
        {
            return false;
        }

        self.interrupt_pane(input, id, Status::Disconnected);
        if let Some(process) = address {
            self.blocks
                .terminals
                .get_mut(&id)
                .expect("bound terminal")
                .process = Some(process);
            self.request_viewer(settings, id, Request::Disconnected);
        }

        true
    }

    pub(crate) fn set_pane_label(&mut self, id: PaneId, label: Option<String>) {
        let Some(process) = self.blocks.terminals.get(&id).and_then(|pane| pane.process) else {
            return;
        };
        if let Ok(Some(work)) = self.catalog.rename_block(&self.host, process, label) {
            self.start(work);
        }
    }
}
