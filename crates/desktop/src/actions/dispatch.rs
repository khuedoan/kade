use crate::window::Desktop;

pub(super) struct Unavailable;

#[derive(Clone, Copy)]
enum Source {
    Desktop,
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionPolicy {
    Workspace,
    WindowOnly,
    KeepPendingPaste,
    ClosePaneList,
    KeepPalette,
    HandlerNotifies,
}
