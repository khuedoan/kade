use super::MAX_LOCAL_TABS;
use crate::workspace::WorkspaceView;
use kade_client::workspace::MoveTarget;
use kade_protocol::WindowId;
use kade_protocol::api::block::TerminalBinding;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropZones {
    Edges,
    EdgesAndCenter,
}

pub(crate) struct PaneMove {
    from: WindowId,
    pane: TerminalBinding,
    target: MoveTarget,
}

enum PaneEditor {
    File(DropZones),
    Host(WindowId),
}

impl WorkspaceView {
    pub(crate) fn can_open_tab(&self, id: WindowId) -> bool {
        self.tabs.len() < MAX_LOCAL_TABS || self.tabs.position(id).is_some()
    }
}
