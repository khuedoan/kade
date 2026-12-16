//! Key definitions, action IDs and terminal appearance. The Lua feature adds configuration files and callbacks.

pub mod commands;
pub mod key;
pub mod theme;

#[cfg(feature = "lua")]
mod lua;
#[cfg(feature = "lua")]
pub mod shortcuts;

#[cfg(feature = "lua")]
pub use lua::{
    ActionContext, ActivityGroup, Argument, CloseConfirmation, Config, Effect, Error, HostTabLimit,
    LastTabAction, MAX_SOURCE_BYTES, MacIcon, Prompt, SessionLimit, SessionTabLimit,
    SidebarPosition, TabTitle, Terminal, TerminalLimit, Workspace, activity, panel, read_source,
};
