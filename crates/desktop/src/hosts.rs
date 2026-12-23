mod deck;
mod feed;
mod forwarding;
pub(crate) mod pairing;
pub(crate) mod preferences;
mod remote;
pub(crate) mod saved;
mod windows;

pub(crate) use self::deck::RemoteView;
pub(super) use self::feed::Feed;
pub(crate) use self::remote::RemoteConnections;
pub(crate) use self::windows::WindowSpec;
use super::workspace::focus_history::FocusHistory;
use crate::actions::Confirmation;
use crate::connection::Host;
use crate::sidebar::Sidebar;
use crate::sidebar::filter::{Choice, Filters};
use crate::window::update_if_alive;
use crate::workspace::{View, WorkspaceView};
use gpui::prelude::*;
use gpui::{App, Entity, EntityId, ScrollHandle, WeakEntity, Window, WindowHandle};
use kade_client::connection::Access;
use kade_client::update::Pending as PendingUpdate;
use kade_protocol::SessionId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct HostViewId(EntityId);

impl HostViewId {
    pub(crate) fn key(self) -> u64 {
        self.0.as_u64()
    }

    #[cfg(test)]
    pub(crate) fn fixture(value: u64) -> Self {
        Self(EntityId::from(value))
    }
}
