mod builtin;
pub(crate) mod control;
mod dispatch;
mod prompt;
mod resolve;
pub(crate) mod shortcuts;

mod command;
mod machines;
mod palette;
mod tab;
mod targets;

pub(crate) use self::command::*;
pub(crate) use self::machines::{HostTask, Invite};
pub(crate) use self::palette::*;
pub(crate) use self::tab::{OtherTabs, TabMark};
