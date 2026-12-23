use crate::workspace::focus_history::PaneFocus;
use kade_client::PaneId;
use kade_protocol::SessionId;

pub(crate) struct QuickTerminal {
    pane: PaneId,
    previous: ReturnTo,
}

#[derive(Clone, Copy)]
enum ReturnTo {
    Pane(Option<PaneFocus>),
    EmptySession(SessionId),
}
