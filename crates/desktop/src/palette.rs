pub(crate) mod commands;
mod input;
mod render;

use crate::actions;
use crate::actions::{
    Command, CommandSearch, DirectoryAction, FindStatus, NameEntry, Page, Palette, PaletteItems,
    PaneTarget, WindowPane,
};
use crate::blocks::Block;
use crate::hosts::saved::{self, SavedPage};
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabView, WorkspaceView};
use gpui::{App, Context, Window};
use kade_client::PaneId;
use kade_client::session::structure::Rejection;
use kade_client::workspace::SessionSave;
use kade_config::commands::{Builtin, Origin};
use kade_protocol::SessionId;
use kade_protocol::api::window::SplitDirection;
use kade_protocol::names::{valid_pane_label, valid_tab_name};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum LabelMatch {
    Exact,
    Prefix,
    WordStarts,
    Contains,
    OtherField,
}
