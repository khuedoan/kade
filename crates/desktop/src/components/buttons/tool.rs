//! Metadata shared by visible toolbar controls and the overflow menu.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Sidebar { open: bool },
    ExitFocus,
    Zoom,
    Restore,

    Activity,
    FindActivity,
    Commands { overflow: bool },

    SplitRight,
    SplitDown,
    Float,
    Dock,
    ClosePane,

    Filter,
    NewTab,

    Sessions,
    NewSession,
    Connect,
}
