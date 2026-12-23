//! Inspect workspace state, recent API operations, and connection changes.

pub(crate) mod network;
mod requests;
mod snapshot;

use crate::window::{APP_ID, Desktop, titlebar};
use crate::workspace::WorkspaceView;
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

impl Source {
    fn from_desktop(app: &Desktop, graphics: Graphics, cx: &gpui::App) -> Self {
        Self::read(&app.workspace, app.settings.ui(), graphics, cx)
    }

    fn read(workspace: &WorkspaceView, ui: Ui, graphics: Graphics, cx: &gpui::App) -> Self {
        let feed = workspace.feed().map(|feed| feed.read(cx));
        Self {
            summary: Snapshot::read(workspace, graphics, cx),
            ui,
            network: feed.map_or_else(Arc::default, |feed| feed.network.entries()),
            scope: feed.and_then(|feed| feed.request_scope().map(Scope::from)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Summary,
    Requests,
    Network,
}

impl Page {
    const ALL: [Self; 3] = [Self::Summary, Self::Requests, Self::Network];

    const fn label(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::Requests => "Requests",
            Self::Network => "Network",
        }
    }

    const fn id(self) -> &'static str {
        match self {
            Self::Summary => "diagnostics-summary",
            Self::Requests => "diagnostics-requests",
            Self::Network => "diagnostics-network",
        }
    }

    const fn copy_label(self) -> &'static str {
        match self {
            Self::Summary => "Copy redacted report",
            Self::Requests => "Copy requests",
            Self::Network => "Copy network history",
        }
    }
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

impl Report {
    fn new(
        state: Source,
        source: WeakEntity<Desktop>,
        source_window: AnyWindowHandle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let copy_focus = cx.focus_handle();
        copy_focus.focus(w, cx);

        let report_window = w.window_handle();
        let close = move |cx: &mut gpui::App| {
            cx.defer(move |cx| {
                let _closed = report_window.update(cx, |_, w, _| w.remove_window());
            });
        };
        let subscriptions = if let Some(source) = source.upgrade() {
            let report = cx.weak_entity();
            let desktop = source.downgrade();
            cx.defer(move |cx| {
                let _observed = source_window.update(cx, |_, source_window, cx| {
                    let _updated = report.update(cx, |report, cx| {
                        report.subscriptions.push(cx.observe_window_bounds(
                            source_window,
                            move |report, w, cx| {
                                if let Some(source) = desktop.upgrade() {
                                    let app = source.read(cx);
                                    let graphics =
                                        Graphics::read(w, app.workspace.view().native_io());
                                    let next = Source::from_desktop(app, graphics, cx);
                                    report.update_source(next, cx);
                                }
                            },
                        ));
                    });
                });
            });
            vec![
                cx.observe(&source, |report, source, cx| {
                    let graphics = report.state.summary.graphics.clone();
                    let next = Source::from_desktop(source.read(cx), graphics, cx);
                    report.update_source(next, cx);
                }),
                cx.observe_release(&source, move |_, _, cx| close(cx)),
                cx.on_window_closed(move |cx, id| {
                    if id == source_window.window_id() {
                        close(cx);
                    }
                }),
            ]
        } else {
            close(cx);
            Vec::new()
        };

        Self {
            state,
            source,
            page: Page::Summary,
            requests: Requests::default(),
            copy_focus,
            copied: false,
            subscriptions,
        }
    }

    fn update_source(&mut self, next: Source, cx: &mut Context<Self>) {
        if self.state == next {
            return;
        }
        if self.state.scope != next.scope {
            self.requests.reset();
            self.copied = false;
        }

        self.state = next;
        cx.notify();
    }

    fn select(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.copied = false;
        if page == Page::Requests && self.requests.idle() {
            self.refresh_requests(cx);
        }
        cx.notify();
    }

    fn refresh_requests(&mut self, cx: &mut Context<Self>) {
        if self.requests.loading() {
            return;
        }
        if let (Some(source), Some(scope)) = (self.source.upgrade(), self.state.scope.clone()) {
            let host = source.read(cx).workspace.host().clone();
            self.requests.load(host, scope, cx);
            self.copied = false;
            cx.notify();
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = match self.page {
            Page::Summary => Some(self.state.summary.redacted_report()),
            Page::Requests => self.requests.copy(),
            Page::Network if self.state.network.is_empty() => None,
            Page::Network => {
                let mut text =
                    String::from("Kade connection history (Unix seconds, change, detail)\n");
                for entry in self.state.network.iter().rev() {
                    let (event, detail) = entry.labels();
                    writeln!(text, "{}\t{event}\t{detail}", seconds(entry.at))
                        .expect("write to string");
                }
                Some(text)
            }
        };
        if let (Some(source), Some(text)) = (self.source.upgrade(), text) {
            source.read(cx).workspace.view().write_clipboard(text, cx);
            self.copied = true;
            cx.notify();
        }
    }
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
