//! Inspect workspace state, recent API operations, and connection changes.

pub(crate) mod network;
mod requests;
mod snapshot;
#[cfg(all(test, feature = "visual-tests"))]
mod tests;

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

impl Diagnostics {
    pub(crate) fn open(
        &mut self,
        workspace: &WorkspaceView,
        ui: Ui,
        source_window: &Window,
        cx: &mut Context<Desktop>,
    ) {
        if self.opening.is_some() {
            return;
        }
        if let Some(report) = self.window
            && report.update(cx, |_, w, _| w.activate_window()).is_ok()
        {
            return;
        }

        let source = cx.weak_entity();
        let source_handle = source_window.window_handle();
        let graphics = Graphics::read(source_window, workspace.view().native_io());
        let state = Source::read(workspace, ui, graphics, cx);
        let bounds = Bounds::centered(None, size(px(560.), px(590.)), cx);
        let open = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(300.), px(320.))),
                window_decorations: cfg!(target_os = "linux").then_some(WindowDecorations::Server),
                app_id: Some(APP_ID.into()),
                ..WindowOptions::default()
            },
            move |w, cx| {
                w.set_window_title("Diagnostics");
                cx.new(|cx| Report::new(state, source, source_handle, w, cx))
            },
        );
        self.opening = Some(Desktop::on_ready(cx, open, |app, result, cx| {
            app.diagnostics.opening = None;
            match result {
                Ok(report) => app.diagnostics.window = Some(report),
                Err(error) => {
                    tracing::warn!(%error, "Cannot open diagnostics");
                    app.feedback.show("Cannot open diagnostics.", cx);
                }
            }
        }));
    }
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

impl Render for Report {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.state.ui;
        let page = self.page;
        let can_copy = match page {
            Page::Summary => true,
            Page::Requests => self.requests.can_copy(),
            Page::Network => !self.state.network.is_empty(),
        };
        let copy = button("diagnostics-copy", page.copy_label(), ui, false, can_copy)
            .track_focus(&self.copy_focus)
            .when(can_copy, |button| {
                button.on_click(cx.listener(|report, _, _, cx| report.copy(cx)))
            });

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ui.canvas))
            .text_size(px(13.))
            .text_color(rgb(ui.text))
            .on_key_down(|event, w, cx| {
                if event.keystroke.key == "escape" {
                    w.remove_window();
                    cx.stop_propagation();
                }
            })
            .children(titlebar::panel(w, ui, "Diagnostics", |_, window, _| {
                window.remove_window();
            }))
            .child(self.page_bar(cx))
            .child(
                div()
                    .id(("diagnostics-scroll", page as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .py_2()
                    .child(self.page_contents()),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(ui.edge))
                    .bg(rgb(ui.chrome))
                    .child(copy)
                    .when(self.copied, |footer| {
                        footer.child(div().text_color(rgb(ui.muted)).child("Copied"))
                    }),
            )
    }
}

impl Report {
    fn page_bar(&self, cx: &Context<Self>) -> Div {
        let ui = self.state.ui;
        let pages = div()
            .id("diagnostics-pages")
            .role(Role::TabList)
            .flex()
            .gap_1()
            .children(Page::ALL.map(|page| {
                button(page.id(), page.label(), ui, self.page == page, true)
                    .role(Role::Tab)
                    .aria_selected(self.page == page)
                    .on_click(cx.listener(move |report, _, _, cx| report.select(page, cx)))
            }));

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(ui.edge))
            .child(pages)
            .when(self.page == Page::Requests, |bar| {
                bar.child(self.request_bar(cx))
            })
    }

    fn request_bar(&self, cx: &Context<Self>) -> Div {
        let ui = self.state.ui;
        let refresh = self.state.scope.is_some() && !self.requests.loading();
        let failed = self.requests.failures_only;
        div()
            .flex()
            .gap_2()
            .child(
                button("diagnostics-failures", "Failures only", ui, failed, true)
                    .aria_toggled(if failed {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .on_click(cx.listener(|report, _, _, cx| {
                        report.requests.failures_only = !report.requests.failures_only;
                        report.copied = false;
                        cx.notify();
                    })),
            )
            .child(
                button("diagnostics-refresh", "Refresh", ui, false, refresh).when(
                    refresh,
                    |button| {
                        button.on_click(cx.listener(|report, _, _, cx| {
                            report.refresh_requests(cx);
                        }))
                    },
                ),
            )
    }

    fn page_contents(&self) -> Div {
        let ui = self.state.ui;
        match self.page {
            Page::Summary => div()
                .child(section("Connection", self.state.summary.connection(), ui))
                .child(section("Sync", self.state.summary.sync(), ui))
                .child(section("Graphics", self.state.summary.graphics.rows(), ui)),
            Page::Requests => self.requests.view(self.state.scope.is_some(), ui),
            Page::Network if self.state.network.is_empty() => div()
                .py_3()
                .text_color(rgb(ui.muted))
                .child("No connection changes recorded."),
            Page::Network => div().children(self.state.network.iter().rev().enumerate().map(
                |(index, entry)| {
                    let (event, detail) = entry.labels();
                    line(index, event, detail, entry.at, ui)
                },
            )),
        }
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    ui: Ui,
    selected: bool,
    enabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(label)
        .tab_stop(enabled)
        .rounded_md()
        .px_2()
        .py_1()
        .border_1()
        .border_color(rgb(if selected { ui.focus } else { ui.edge }))
        .focus(|style| style.border_color(rgb(ui.focus)))
        .bg(rgb(if selected { ui.selection } else { ui.surface }))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|style| style.bg(rgb(ui.selection)))
        })
        .when(!enabled, |button| {
            button
                .aria_description("Unavailable")
                .text_color(rgb(ui.muted))
        })
        .child(label)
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

fn section(
    title: &'static str,
    facts: impl IntoIterator<Item = (&'static str, SharedString)>,
    ui: Ui,
) -> Div {
    div()
        .pb_3()
        .child(
            div()
                .id(title)
                .role(Role::Heading)
                .aria_label(title)
                .py_2()
                .border_b_1()
                .border_color(rgb(ui.edge))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ui.title))
                .child(title),
        )
        .children(facts.into_iter().map(|(label, value)| {
            div()
                .flex()
                .gap_2()
                .items_start()
                .py_1()
                .child(
                    div()
                        .w(px(132.))
                        .flex_shrink_0()
                        .text_color(rgb(ui.muted))
                        .child(label),
                )
                .child(div().min_w_0().flex_1().whitespace_normal().child(value))
        }))
}
