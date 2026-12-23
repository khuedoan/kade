use super::{MAX_LOCAL_TABS, TabView, WorkspaceView};
use crate::window::input::{ClosingPane, InputState};

#[derive(Clone, Copy)]
pub(super) enum TerminalRemoval {
    Exited,
    LaunchFailed,
}

pub(crate) struct PrunedTerminal {
    pub(crate) was_focused: bool,
    pub(crate) selected: Option<usize>,
    pub(crate) closing: Option<ClosingPane>,
}
