use crate::window::Desktop;
use gpui::{Context, Window};

pub(super) struct Unavailable;

pub(super) struct Dispatch<'a, 'cx> {
    pub(super) window: &'a Window,
    mode: Mode<'a, 'cx>,
}

enum Mode<'a, 'cx> {
    Check(&'a Desktop),
    Run {
        desktop: &'a mut Desktop,
        cx: &'a mut Context<'cx, Desktop>,
        source: Source,
    },
}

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
