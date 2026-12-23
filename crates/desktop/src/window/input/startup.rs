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
