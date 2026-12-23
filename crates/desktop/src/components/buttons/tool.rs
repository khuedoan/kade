//! Metadata shared by visible toolbar controls and the overflow menu.

use kade_config::commands::Builtin;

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

pub(crate) struct ToolDetails {
    pub(super) id: &'static str,
    pub(super) icon: &'static str,
    pub(crate) label: &'static str,
    pub(crate) action: Builtin,
}
