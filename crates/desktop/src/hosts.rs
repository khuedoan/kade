mod deck;
mod feed;
mod forwarding;
pub(crate) mod pairing;
pub(crate) mod preferences;
mod remote;
pub(crate) mod saved;
mod shared;
mod windows;

pub(crate) use self::deck::RemoteView;
pub(super) use self::feed::Feed;
pub(crate) use self::preferences::initial_windows;
pub(crate) use self::remote::RemoteConnections;
pub(crate) use self::windows::WindowSpec;
use super::workspace::focus_history::FocusHistory;
use crate::actions::Confirmation;
use crate::connection::Host;
use crate::sidebar::Sidebar;
use crate::sidebar::filter::{Choice, Filters};
use crate::window::{Desktop, update_if_alive};
use crate::workspace::{View, WorkspaceView};
use gpui::prelude::*;
use gpui::{App, Entity, EntityId, ScrollHandle, WeakEntity, Window, WindowHandle};
use kade_client::connection::Access;
use kade_client::update::Pending as PendingUpdate;
use kade_protocol::SessionId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct HostViewId(EntityId);

impl HostViewId {
    pub(crate) fn current(cx: &Context<Desktop>) -> Self {
        Self(cx.entity_id())
    }

    pub(crate) fn of(view: &Entity<Desktop>) -> Self {
        Self(view.entity_id())
    }

    pub(crate) fn key(self) -> u64 {
        self.0.as_u64()
    }

    #[cfg(test)]
    pub(crate) fn fixture(value: u64) -> Self {
        Self(EntityId::from(value))
    }
}

/// A Kade window with a shared host list and an active desktop.
#[cfg_attr(
    not(feature = "scene"),
    expect(
        unreachable_pub,
        reason = "Only isolated scenes expose the typed GPUI root"
    )
)]
pub struct HostDeck {
    hosts: Entity<Hosts>,
    title: String,
}

pub(crate) struct Hosts {
    views: Vec<HostView>,
    order: Vec<String>,

    sidebar_filter: String,
    filters: Filters<HostViewId>,
    pub(crate) sidebar_width: super::sidebar::resize::SidebarWidth,
    pub(crate) tab_scroll: ScrollHandle,
    pub(crate) activity_scroll: Option<ScrollHandle>,

    active: HostViewId,
    window: WindowHandle<HostDeck>,
    pub(crate) focus_history: FocusHistory,
    pub(crate) open_panel: Option<String>,
}

struct HostView {
    identity: String,
    desktop: Entity<Desktop>,
}

impl Hosts {
    fn active_view(&self) -> Entity<Desktop> {
        self.view(self.active)
            .expect("active host belongs to this window")
    }

    fn index(&self, id: HostViewId) -> Option<usize> {
        self.views
            .iter()
            .position(|view| HostViewId::of(&view.desktop) == id)
    }

    fn view(&self, id: HostViewId) -> Option<Entity<Desktop>> {
        Some(self.views[self.index(id)?].desktop.clone())
    }
}

impl HostDeck {
    pub(crate) fn active(&self, cx: &App) -> Entity<Desktop> {
        self.hosts.read(cx).active_view()
    }
}

/// The other machines in the same window.
pub(crate) struct Machines {
    pub(crate) hosts: WeakEntity<Hosts>,
    pub(crate) access: Access,
}

impl Machines {
    pub(crate) fn active_host_window(&self, cx: &Context<Desktop>) -> bool {
        self.is_visible_host(cx)
            && self
                .host_window(cx)
                .is_some_and(|window| cx.active_window() == Some(window.into()))
    }

    pub(crate) fn update(
        &self,
        cx: &mut impl gpui::AppContext,
        update: impl FnOnce(&mut Hosts, &mut Context<Hosts>),
    ) {
        update_if_alive(&self.hosts, cx, update);
    }

    pub(crate) fn host_state<'a>(&self, cx: &'a App) -> Option<&'a Hosts> {
        Some(self.hosts.upgrade()?.read(cx))
    }

    pub(crate) fn host_window(&self, cx: &App) -> Option<WindowHandle<HostDeck>> {
        Some(self.host_state(cx)?.window)
    }

    pub(crate) fn sidebar_filter<'a>(&self, cx: &'a App) -> &'a str {
        self.host_state(cx)
            .map_or("", |hosts| &hosts.sidebar_filter)
    }

    pub(crate) fn set_sidebar_filter(&self, filter: &str, cx: &mut App) {
        if self.sidebar_filter(cx) != filter {
            self.update(cx, |hosts, cx| {
                filter.clone_into(&mut hosts.sidebar_filter);
                cx.notify();
            });
        }
    }

    pub(crate) fn is_visible_host(&self, cx: &Context<Desktop>) -> bool {
        self.host_state(cx)
            .is_some_and(|hosts| hosts.active == HostViewId::current(cx))
    }
}
