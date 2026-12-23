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
use std::time::SystemTime;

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

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn time_label(time: SystemTime) -> SharedString {
    let s = seconds(time) % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3_600, s / 60 % 60, s % 60).into()
}

fn line(
    index: usize,
    title: &'static str,
    detail: &'static str,
    at: SystemTime,
    ui: Ui,
) -> Stateful<Div> {
    let time = time_label(at);
    div()
        .id(("diagnostic-entry", index))
        .role(Role::Group)
        .aria_label(title)
        .aria_description(format!("{detail} {time}"))
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(rgb(ui.edge))
        .py_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .text_color(rgb(ui.muted))
                .child(time)
                .when(!detail.is_empty(), |row| row.child(detail)),
        )
}
