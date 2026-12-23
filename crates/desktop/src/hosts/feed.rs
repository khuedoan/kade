//! Share one set of host subscriptions for the lifetime of its windows.

use super::{Desktop, Host};
use crate::diagnostics::network::{History, Route};
use crate::hosts::forwarding::Forwards;
use crate::resume::{HostViews, ViewPreferences};
use gpui::prelude::*;
use gpui::{App, Entity, EventEmitter, Global, Task, WeakEntity};
use kade_client::host::{ActivityFeed, Change, HostActivity, ServerEngine, Snapshot};
use kade_client::hub::checkpoint::Checkpoint;
use kade_client::hub::{Hub, Update};
use kade_client::{Connection, Error};
use kade_protocol::BootId;
use std::collections::HashMap;
use std::rc::Rc;

struct HostClients {
    hub: Hub,
    views: HashMap<String, Vec<WeakEntity<Desktop>>>,
}

impl Global for HostClients {}

pub(crate) struct Joined {
    pub(crate) feed: Entity<Feed>,
    pub(crate) first: bool,
    pub(crate) saved: Option<Checkpoint<ViewPreferences>>,
}

pub(crate) struct Feed {
    host: Host,
    pub(crate) views: Rc<HostViews>,
    current: Option<Snapshot>,
    connection: Option<Connection>,
    paths: Option<Task<()>>,
    pub(crate) network: History,
    pub(super) forwards: Forwards,
}

impl EventEmitter<Change> for Feed {}

impl Feed {
    pub(crate) fn server<'a>(&self, cx: &'a App) -> Option<&'a ServerEngine> {
        cx.global::<HostClients>().hub.server(self.host.identity())
    }

    pub(crate) fn request_scope(&self) -> Option<(Connection, BootId)> {
        let boot = self.current.as_ref()?.workspace.catalog.version.epoch;
        Some((self.connection.clone()?, boot))
    }

    pub(crate) fn replacement_for(&self, previous: &Host) -> Option<Host> {
        (previous.access_denied()
            && !self.host.access_denied()
            && previous.identity() == self.host.identity())
        .then(|| self.host.clone())
    }
}
