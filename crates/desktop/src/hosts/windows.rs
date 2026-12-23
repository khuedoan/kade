//! One entry per native workspace, independent of the tabs on each machine.

use super::preferences::{self, MAX_WINDOWS, SavedWindow, WindowSet};
use super::{Desktop, Host, HostDeck, Hosts, RemoteConnections};
use crate::resume::ViewPreferences;
use crate::window::{self, Placement};
use async_channel::Sender;
use gpui::{App, AppContext as _, Context, Task, Window, WindowHandle, WindowId};
use kade_protocol::{SessionId, WindowId as TabId};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct WindowSpec {
    pub(crate) machines: Vec<(Host, Option<String>)>,
    pub(crate) placement: Option<Placement>,
    pub(crate) tab: Option<TabId>,
    pub(super) sidebar_width: Option<i32>,
    pub(super) views: BTreeMap<String, ViewPreferences>,
}

impl WindowSpec {
    pub(crate) const fn new(machines: Vec<(Host, Option<String>)>) -> Self {
        Self {
            machines,
            placement: None,
            tab: None,
            sidebar_width: None,
            views: BTreeMap::new(),
        }
    }
}

pub(super) struct OpenWindows {
    live: Vec<(WindowId, WindowSpec)>,
    last: Option<WindowSpec>,
    updates: Option<Sender<WindowSet<SavedWindow>>>,
    opening: usize,
}
