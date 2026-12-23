//! Inspect workspace state, recent API operations, and connection changes.

pub(crate) mod network;
mod requests;
mod snapshot;

use crate::window::{APP_ID, Desktop, titlebar};
use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, Bounds, Context, Div, FocusHandle, FontWeight, Role, SharedString, Stateful,
    Subscription, Task, Toggled, WeakEntity, Window, WindowBounds, WindowDecorations, WindowHandle,
    WindowOptions, div, px, rgb, size,
};
use kade_config::theme::Ui;
use network::Entry;
use requests::{Requests, Scope};
use snapshot::{Graphics, Snapshot};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Diagnostics {
    window: Option<WindowHandle<Report>>,
    opening: Option<Task<()>>,
}

#[derive(PartialEq)]
struct Source {
    summary: Snapshot,
    ui: Ui,
    network: Arc<VecDeque<Entry>>,
    scope: Option<Scope>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Summary,
    Requests,
    Network,
}

struct Report {
    state: Source,
    source: WeakEntity<Desktop>,
    page: Page,
    requests: Requests,
    copy_focus: FocusHandle,
    copied: bool,
    subscriptions: Vec<Subscription>,
}
