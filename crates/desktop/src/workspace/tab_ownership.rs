use super::{MAX_LOCAL_TABS, TabView, WorkspaceView};
use crate::window::input::{ClosingPane, InputState};

impl WorkspaceView {
    pub(crate) fn restore_host_tab_order(&mut self) -> bool {
        self.tabs
            .apply_host_order(self.tab_edits.order(self.catalog.tabs()))
    }
}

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
