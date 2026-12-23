//! Share one set of host subscriptions for the lifetime of its windows.

use super::Host;
use crate::diagnostics::network::{History, Route};
use crate::hosts::forwarding::Forwards;
use crate::resume::{HostViews, ViewPreferences};
use gpui::prelude::*;
use gpui::{App, Entity, EventEmitter, Global, Task, WeakEntity};
use kade_client::host::{ActivityFeed, Change, HostActivity, ServerEngine, Snapshot};
use kade_client::{Connection, Error};
use std::rc::Rc;

pub(crate) struct Feed {
    host: Host,
    pub(crate) views: Rc<HostViews>,
    current: Option<Snapshot>,
    connection: Option<Connection>,
    paths: Option<Task<()>>,
    pub(crate) network: History,
    pub(super) forwards: Forwards,
}
