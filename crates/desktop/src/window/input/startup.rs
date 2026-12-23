use super::{InputState, PendingEvent, PendingInput};
use kade_client::PaneId;
use kade_client::terminal::viewer::Viewer;
use kade_protocol::{BootId, ProcessRef, SessionId, WindowId};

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

impl InputState {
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
