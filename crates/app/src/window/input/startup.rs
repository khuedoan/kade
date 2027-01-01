use super::{InputState, PendingEvent, PendingInput};
use crate::window::Desktop;
use crate::workspace::{View, WorkspaceView};
use gpui::{Context, Keystroke, Modifiers};
use kade_client::PaneId;
use kade_client::host::HostSnapshot;
use kade_client::terminal::viewer::Viewer;
use kade_protocol::terminal::KeyAction;
use kade_protocol::{BootId, ProcessRef, SessionId, WindowId};
use std::mem;
use std::ops::ControlFlow;
use std::sync::Arc;

const INTERRUPTED: &str =
    "Startup input discarded. When the terminal is ready, press Esc and retype the full command.";
const OVERFLOW: &str = "Too many keys. Startup input discarded. When the terminal is ready, press Esc and retype the full command.";

#[derive(Default)]
pub(super) enum StartupInput {
    #[default]
    Inactive,
    Catalog(PendingInput),
    Screen(StartupScreen),
    Interrupted(&'static str),
}

pub(super) struct StartupScreen {
    selection: StartupSelection,
    viewer: Viewer,
    boot: BootId,
    input: PendingInput,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct StartupSelection {
    pane: PaneId,
    tab: WindowId,
    session: Option<SessionId>,
}

impl StartupSelection {
    fn focused(workspace: &WorkspaceView) -> Option<Self> {
        Some(Self {
            pane: workspace.focused_pane()?,
            tab: workspace.tabs().current().id,
            session: workspace.current_tab_session(),
        })
    }

    fn confirmed(self, workspace: &WorkspaceView, process: ProcessRef) -> bool {
        workspace.panes()[&self.pane].process == Some(process)
            && workspace.catalog().process_name(process).is_some()
            && workspace
                .catalog()
                .owner(process.block)
                .is_some_and(|owner| (owner.id, owner.session) == (self.tab, self.session))
    }
}

impl StartupInput {
    fn take_catalog(&mut self) -> Option<PendingInput> {
        if let Self::Catalog(input) = self {
            let input = mem::take(input);
            *self = Self::Inactive;
            return Some(input);
        }
        None
    }

    pub(super) fn queue<F: FnOnce() -> PendingEvent>(
        &mut self,
        event: F,
    ) -> ControlFlow<Option<&'static str>, F> {
        let input = match self {
            Self::Inactive => return ControlFlow::Continue(event),
            Self::Interrupted(message) => return ControlFlow::Break(Some(message)),
            Self::Catalog(input) | Self::Screen(StartupScreen { input, .. }) => input,
        };
        let event = event();
        if input.is_empty()
            && matches!(
                event,
                PendingEvent::Key {
                    action: KeyAction::Release,
                    ..
                }
            )
        {
            return ControlFlow::Break(None);
        }
        if input.push(|| event).is_err() {
            *self = Self::Interrupted(OVERFLOW);
            return ControlFlow::Break(Some(OVERFLOW));
        }
        ControlFlow::Break(None)
    }
}

impl InputState {
    pub(crate) fn start_initial_input(&mut self) {
        self.keyboard.startup = StartupInput::Catalog(PendingInput::default());
    }

    pub(crate) fn cancel_startup_input(&mut self) {
        let next = match &self.keyboard.startup {
            StartupInput::Catalog(input) if !input.is_empty() => {
                StartupInput::Interrupted(INTERRUPTED)
            }
            StartupInput::Screen(screen) if screen.input.is_empty() => StartupInput::Inactive,
            StartupInput::Screen(_) => StartupInput::Interrupted(INTERRUPTED),
            _ => return,
        };
        self.keyboard.startup = next;
    }

    pub(super) fn cancel_startup_pane(&mut self, id: PaneId) {
        if matches!(&self.keyboard.startup, StartupInput::Screen(screen) if screen.selection.pane == id)
        {
            self.cancel_startup_input();
        }
    }
}

impl Desktop {
    pub(crate) fn receive_workspace(
        &mut self,
        snapshot: &Arc<HostSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let input = self
            .input
            .keyboard
            .startup
            .take_catalog()
            .filter(|input| !input.is_empty());
        let expects_first_terminal = input.is_some()
            && !matches!(self.workspace.view(), View::OpeningTab(_))
            && self.workspace.current_session().is_none();
        let previous = input.as_ref().and_then(|_| {
            let selection = StartupSelection::focused(&self.workspace)?;
            let process = self.workspace.panes()[&selection.pane].process?;
            Some((selection, process))
        });
        let empty = !self.workspace.catalog().connected()
            && snapshot.tabs().is_empty()
            && snapshot.catalog.terminals.is_empty();
        self.apply_catalog(snapshot, cx);
        let create = empty
            && (!self.workspace.view().native_io() || self.client_control.owns_host_events())
            && self.workspace.host().is_this_computer()
            && self.workspace.layout().is_empty();
        if create {
            self.replace_empty_tab(cx);
        }

        let Some(input) = input else {
            return;
        };
        let selection = StartupSelection::focused(&self.workspace);
        let confirmed = previous.is_some_and(|(before, process)| {
            selection == Some(before) && before.confirmed(&self.workspace, process)
        });
        let first_terminal = create
            && expects_first_terminal
            && previous.is_none()
            && snapshot.catalog.sessions.len() <= 1;
        if let Some(selection) = selection.filter(|_| confirmed || first_terminal)
            && !self.ui_has_keyboard()
            && self.machines.active_host_window(cx)
            && let Some(boot) = self.workspace.catalog().live_epoch()
        {
            self.workspace.wake_pane(&self.settings, selection.pane);
            if let Some(tx) = &self.workspace.panes()[&selection.pane].tx {
                self.input.keyboard.startup = StartupInput::Screen(StartupScreen {
                    selection,
                    viewer: tx.viewer(),
                    boot,
                    input,
                });
                return;
            }
        }
        self.interrupt_startup_input(cx);
    }

    pub(crate) fn finish_startup_input(
        &mut self,
        id: PaneId,
        confirmed_process: Option<ProcessRef>,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.input.keyboard.startup;
        if !matches!(state, StartupInput::Screen(screen) if screen.selection.pane == id) {
            return;
        }
        let StartupInput::Screen(screen) = mem::take(state) else {
            unreachable!();
        };
        if screen.input.is_empty() {
            return;
        }

        let pane = &self.workspace.panes()[&id];
        if screen.viewer.active_pane() == Some(id)
            && confirmed_process.is_some_and(|process| process.boot == screen.boot)
            && confirmed_process == pane.process
            && self.workspace.catalog().live_epoch() == Some(screen.boot)
            && StartupSelection::focused(&self.workspace) == Some(screen.selection)
            && self.machines.active_host_window(cx)
            && !self.ui_has_keyboard()
            && pane.status.has_screen()
            && !pane.private_input
            && !pane.input_paused
        {
            self.replay_input(screen.input, None, cx);
        } else {
            self.interrupt_startup_input(cx);
        }
    }

    fn interrupt_startup_input(&mut self, cx: &mut Context<Self>) {
        self.input.keyboard.startup = StartupInput::Interrupted(INTERRUPTED);
        self.feedback.show(INTERRUPTED, cx);
    }

    pub(super) fn cancel_startup_key(
        &mut self,
        key: &Keystroke,
        held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let escape = key.key == "escape" && key.modifiers == Modifiers::none();
        let interrupt = key.key == "c" && key.modifiers == Modifiers::control();
        if !(escape || interrupt) {
            return false;
        }

        match &mut self.input.keyboard.startup {
            StartupInput::Inactive => return false,
            _ if held => return self.input.keyboard.held_keys.suppressed.contains(&key.key),
            StartupInput::Catalog(input) | StartupInput::Screen(StartupScreen { input, .. }) => {
                *input = PendingInput::default();
            }
            StartupInput::Interrupted(message) => {
                let ready = self.workspace.catalog().connected()
                    && self
                        .workspace
                        .focused_pane()
                        .is_some_and(|id| self.workspace.panes()[&id].status.has_screen());
                if ready {
                    self.input.keyboard.startup = StartupInput::Inactive;
                    self.feedback.dismiss();
                } else {
                    self.feedback.show(*message, cx);
                }
            }
        }
        self.input.keyboard.held_keys.suppress(key);
        cx.notify();
        true
    }
}
