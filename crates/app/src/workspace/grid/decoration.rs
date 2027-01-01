use super::{Cell, Focus, Header, Surface};
use crate::blocks::preview::FileDrag;
use crate::components::chrome;
use crate::components::chrome::metrics;
use crate::resume::PanePreferences;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, ExternalPaths, MouseButton, Stateful, Window, div, px, rgb, transparent_black};
use kade_client::terminal::ScreenStatus as Status;

impl Cell {
    pub(super) fn container(&self, app: &Desktop, pane_ui: Ui) -> Div {
        let ui = app.settings.ui();
        let selected = self.selected();
        let highlight = self.focus == Focus::Selected { highlight: true };

        super::panel(self.layout.rect)
            .flex()
            .flex_col()
            .bg(rgb(pane_ui.canvas))
            .when(self.layout.surface == Surface::Card, |pane| {
                chrome::pane_card(pane_ui, pane, highlight)
            })
            .when(self.layout.surface == Surface::Outline, |pane| {
                pane.border_1().border_color(if selected {
                    rgb(ui.focus).into()
                } else {
                    transparent_black()
                })
            })
            .when(self.layout.surface == Surface::Floating, |pane| {
                let highlight =
                    highlight && app.settings.config.workspace.pane_focus_highlight == Some(true);
                chrome::floating_card(pane_ui, pane, highlight, self.joined)
            })
            .overflow_hidden()
    }

    pub(super) fn header(
        &self,
        ui: Ui,
        title: Stateful<Div>,
        indicator: Option<chrome::ActivityIndicator>,
        color: Option<u32>,
    ) -> Stateful<Div> {
        let id = self.id;
        let layout = self.layout.title_layout;
        let band = color
            .or_else(|| (self.layout.header == Header::OnHover).then_some(ui.surface))
            .map(|fill| chrome::PaneEdge::Top.background(fill, self.inner_radius(), self.joined));
        chrome::pane_header(
            ui,
            title,
            self.selected(),
            indicator,
            PanePreferences::PADDING,
            band,
        )
        .id(("pane-header", id.get()))
        .debug_selector(|| format!("pane-header-{id}"))
        .h(px(layout.height))
        .pt(px(layout.height - chrome::PANE_HEADER_HEIGHT))
        .pl(px(layout.left))
        .pr(px(layout.right))
    }

    pub(super) fn with_header(
        &self,
        app: &Desktop,
        tile: Stateful<Div>,
        body: impl IntoElement,
        make_title: impl FnOnce() -> Stateful<Div>,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let id = self.id;
        let tile = tile
            .group("pane")
            .on_drop(cx.listener(Desktop::drop_on_pane))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, _, _, cx| app.press_pane(id, cx)),
            );

        let build = || {
            if self.layout.title_layout.width < metrics::PANE_BUTTON {
                div()
                    .id(("pane-header", id.get()))
                    .debug_selector(|| format!("pane-header-{id}"))
                    .h(px(self.layout.title_layout.height))
                    .flex_shrink_0()
            } else {
                make_title()
            }
        };

        match self.layout.header {
            Header::Visible => tile.child(build()).child(body),
            Header::Hidden => tile.child(body),
            Header::OnHover => {
                let overlay = (app.input.pointer.hovered_pane == Some(id)).then(|| {
                    build()
                        .absolute()
                        .top(px(self.border()))
                        .left(px(self.border()))
                        .right(px(self.border()))
                        .occlude()
                        .on_drop(cx.listener(Desktop::drop_on_pane))
                });
                tile.child(body)
                    .children(overlay)
                    .child(self.hover_area(cx))
            }
        }
    }

    pub(super) fn decorate(
        &self,
        app: &Desktop,
        pane_ui: Ui,
        view: Div,
        inline_find: Option<Div>,
        window: &Window,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let id = self.id;
        let ui = app.settings.ui();
        let pane = &app.workspace.blocks.terminals[&id];

        let tile = self
            .container(app, pane_ui)
            .on_drop(cx.listener(move |app, paths: &ExternalPaths, _, cx| {
                app.insert_paths(id, paths.paths(), cx);
            }))
            .on_drop(cx.listener(move |app, file: &FileDrag, _, cx| app.drop_file(id, file, cx)))
            .id(("terminal-tile", id.get()))
            .debug_selector(|| format!("terminal-tile-{id}"));
        let body = div()
            .id(("pane-body", id.get()))
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(view)
            .when(self.drag_handle, |body| {
                app.workspace.draggable_pane(
                    ui,
                    body,
                    id,
                    app.workspace.pane_label(pane).to_owned().into(),
                    cx,
                )
            });
        let make_title = || self.title(app, pane_ui.canvas, inline_find, window, cx);

        self.with_header(app, tile, body, make_title, cx)
            .children(pane.message().map(|message| self.status(app, message, cx)))
    }

    fn hover_area(&self, cx: &Context<Desktop>) -> Stateful<Div> {
        let id = self.id;
        div()
            .id(("pane-hover", id.get()))
            .absolute()
            .inset_0()
            .on_hover(cx.listener(move |app, inside: &bool, _, cx| {
                if *inside {
                    app.input.pointer.hovered_pane = Some(id);
                } else if app.input.pointer.hovered_pane == Some(id) {
                    app.input.pointer.hovered_pane = None;
                } else {
                    return;
                }

                cx.notify();
            }))
    }

    fn status(&self, app: &Desktop, message: &str, cx: &Context<Desktop>) -> Div {
        use crate::components::chrome::Pressable as _;

        let id = self.id;
        let ui = app.settings.ui();
        let pane = &app.workspace.blocks.terminals[&id];

        if matches!(pane.status, Status::Connecting) && !pane.waiting_for_control() {
            return div()
                .absolute()
                .bottom(px(8.))
                .left(px(12.))
                .right(px(12.))
                .truncate()
                .text_xs()
                .text_color(rgb(ui.muted))
                .child(message.to_owned());
        }

        div()
            .absolute()
            .bottom(px(self.border()))
            .left(px(self.border()))
            .right(px(self.border()))
            .child(chrome::PaneEdge::Bottom.background(ui.chrome, self.inner_radius(), self.joined))
            .px_3()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(rgb(if pane.status.is_closed() {
                ui.error
            } else {
                ui.warning
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(message.to_owned()),
            )
            .when(matches!(pane.status, Status::Disconnected), |bar| {
                bar.child(
                    div()
                        .id(("retry-connection", id.get()))
                        .rounded_md()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .text_color(rgb(ui.title))
                        .bg(rgb(ui.surface))
                        .hover(|button| button.bg(rgb(ui.selection)))
                        .child("Retry")
                        .on_press(cx.listener(move |app, _, _, cx| {
                            app.workspace.retry_pane(&app.settings, id);
                            cx.notify();
                        })),
                )
            })
    }
}
