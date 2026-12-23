use crate::hosts::{HostDeck, HostViewId, Machines};
use kade_client::PaneId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneFocus {
    id: PaneId,
    scoped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Location {
    host: HostViewId,
    pane: PaneFocus,
}

#[derive(Default)]
pub(crate) struct FocusHistory {
    entries: Vec<Location>,
    index: usize,
}
