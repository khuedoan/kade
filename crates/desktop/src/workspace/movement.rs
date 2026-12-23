use super::MAX_LOCAL_TABS;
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
