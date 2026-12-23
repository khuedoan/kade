use super::network::Route;
use gpui::{App, GpuSpecs, SharedString, Window};
use kade_client::host::{ActivityFeed, ServerEngine};
use std::fmt::Write as _;

#[derive(PartialEq)]
pub(super) struct Snapshot {
    host: HostStatus,
    route: Route,
    catalog: CatalogStatus,
    activity: Option<ActivityFeed>,
    pending_tabs: usize,
    terminal: Option<TerminalStatus>,
    pub(super) graphics: Graphics,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostStatus {
    Online,
    Connecting,
    Reconnecting,
    WaitingToConnect,
    WaitingToRetry,
    AccessDenied,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogStatus {
    None,
    Cached,
    Current,
    Behind(u64),
    DifferentRun,
    Ahead,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalStatus {
    Dormant,
    Waiting,
    Live,
    Busy,
    Disconnected,
    Closed,
}

#[derive(Clone, PartialEq)]
pub(super) struct Graphics {
    renderer: Option<&'static str>,
    scale: f32,
    adapter: Option<Adapter>,
}

#[derive(Clone, PartialEq, Eq)]
struct Adapter {
    software: bool,
    name: SharedString,
    driver: SharedString,
    version: SharedString,
}
