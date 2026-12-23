//! Metadata shared by visible toolbar controls and the overflow menu.

use crate::window::Desktop;
use gpui::Context;
use kade_config::commands::Builtin;
use kade_protocol::api::window::SplitDirection;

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

impl Desktop {
    pub(crate) fn tool_details(&self, tool: Tool, cx: &Context<Self>) -> ToolDetails {
        match tool {
            Tool::Sidebar { open } => {
                let icon = if self.settings.sidebar_on_right() {
                    "panel-right"
                } else {
                    "panel-left"
                };
                let label = if open { "Hide sidebar" } else { "Show sidebar" };
                command("sidebar", icon, Builtin::ToggleSidebar).label(label)
            }
            Tool::Activity => {
                let label = if self.machines.activity_sidebar_open(cx) {
                    "Show tab sidebar"
                } else {
                    "Show Activity sidebar"
                };
                command("activity", "bell", Builtin::ToggleActivitySidebar).label(label)
            }
            Tool::Commands { overflow } => {
                let icon = if overflow { "ellipsis" } else { "command" };
                command("commands", icon, Builtin::OpenCommandPalette).label("Command palette")
            }
            Tool::Filter => command(
                "filter-sidebar-button",
                "list-filter",
                Builtin::FilterSidebar,
            )
            .label("Filter machines and tabs"),
            Tool::NewSession => command("new-session", "layers-plus", Builtin::NewSession),
            Tool::Connect => command(
                "connect-host",
                "boxes-linked",
                if self.machines.access.remote() {
                    Builtin::ConnectToHost
                } else {
                    Builtin::RemoteHosts
                },
            ),

            Tool::NewTab => command("new-tab", "plus", Builtin::NewTab),
            Tool::ClosePane => command("close-pane", "x", Builtin::ClosePane),
            Tool::ExitFocus => command("exit-focus", "minimize-2", Builtin::ToggleFocusMode)
                .label("Exit Focus Mode"),
            Tool::Zoom => {
                command("zoom-pane", "maximize-2", Builtin::ZoomOrRestorePane).label("Zoom pane")
            }
            Tool::Restore => command("restore-splits", "minimize-2", Builtin::ZoomOrRestorePane)
                .label("Restore splits"),
            Tool::FindActivity => {
                command("find-activity", "search", Builtin::Activity).label("Find activity")
            }
            Tool::SplitRight => command(
                "split-right",
                "columns-2",
                Builtin::Split(SplitDirection::Right),
            )
            .label("Split right"),
            Tool::SplitDown => {
                command("split-down", "rows-2", Builtin::Split(SplitDirection::Down))
                    .label("Split down")
            }
            Tool::Float => command(
                "float-pane",
                "picture-in-picture-2",
                Builtin::FloatOrDockPane,
            )
            .label("Float pane"),
            Tool::Dock => command("float-pane", "panels-top-left", Builtin::FloatOrDockPane)
                .label("Dock pane"),
            Tool::Sessions => {
                command("sessions", "layers", Builtin::SwitchSession).label("Find session")
            }
        }
    }
}

impl ToolDetails {
    const fn label(self, label: &'static str) -> Self {
        Self { label, ..self }
    }
}

const fn command(id: &'static str, icon: &'static str, action: Builtin) -> ToolDetails {
    ToolDetails {
        id,
        icon,
        label: action.label(),
        action,
    }
}
