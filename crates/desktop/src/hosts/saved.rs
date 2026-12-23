use crate::hosts::HostViewId;
mod directory;

pub(super) use directory::Directory;

use super::{RemoteConnections, RemoteView};
use crate::actions::{
    Command, CommandSearch, Confirmation, HostAction, Page, Palette, PaletteItems, forget_scope,
};
use kade_client::connection::hosts::{HostKey, SavedHost};

pub(crate) enum SavedPage {
    Commands(CommandSearch),
    Picker(HostAction),
    AfterForget { action: HostAction, key: HostKey },
}
