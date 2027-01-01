use crate::actions::Command;
use crate::blocks::Block;
use crate::blocks::terminal::pane::Pane;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::chrome::{Pressable as _, metrics};
use crate::components::{buttons, chrome};
use crate::cycle::{AtEdge, Cycle};
use crate::hosts::HostViewId;
use crate::layout;
use crate::settings::Settings;
use crate::tabs::drag::DraggedPane;
use crate::theme::readable_accent;
use crate::window::toolbar::FOCUS_CONTROLS_WIDTH;
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{Div, Keystroke, Modifiers, Role, SharedString, Stateful, Window, div, px, rgb, svg};
use kade_client::PaneId;
use kade_config::commands::Builtin;
use kade_protocol::api::window::PanePlacement;

impl<'a> Block<'a> {
    fn sidebar(self, workspace: &WorkspaceView) -> (&'static str, Option<&'a Pane>) {
        match self {
            Self::Terminal(pane, _) => (workspace.pane_icon(pane), Some(pane)),
            Self::File(_) => ("document", None),
        }
    }
}

impl Desktop {
    pub(crate) fn focus_sidebar_key(
        &mut self,
        key: &Keystroke,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if key.modifiers != Modifiers::default() {
            return;
        }

        let direction = match key.key.as_str() {
            "escape" | "enter" => return self.run(&Command::Action(Builtin::ToggleSidebar), w, cx),
            "up" => Cycle::Previous,
            "down" => Cycle::Next,
            _ => return,
        };

        let order = self.workspace.display_layout().ordered_panes();
        let Some(active) = order
            .iter()
            .position(|&id| Some(id) == self.workspace.focused_display_pane())
        else {
            return;
        };

        if let Some(&id) = direction.select(&order, Some(active), AtEdge::Wrap) {
            self.focus_id(id, cx);
        }
    }

    pub(crate) fn pane_sidebar(&mut self, order: &[PaneId], w: &Window, cx: &Context<Self>) -> Div {
        let ui = self.settings.ui();
        let sidebar_on_right = self.settings.sidebar_on_right();

        let opposite = if sidebar_on_right {
            titlebar::native_controls_width(w).max(FOCUS_CONTROLS_WIDTH)
        } else {
            FOCUS_CONTROLS_WIDTH
        };
        let available = (f32::from(w.viewport_size().width) - opposite).max(0.);
        let width =
            layout::logical_pixels(self.settings.sidebar_width(&self.machines, cx)).min(available);

        let host = HostViewId::current(cx);
        let draggable = order.len() > 1 && self.workspace.active_editor().is_some();
        let focused = self.workspace.focused_display_pane();
        let scroll = self.sidebar.pane_scroll(focused, order);

        let list = div()
            .id("sidebar-panes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(order.iter().map(|&id| {
                self.workspace
                    .sidebar_pane(&self.settings, id, host, draggable, cx)
            }));

        div()
            .w(px(width))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(ui.chrome))
            .when(self.settings.pane_style.compact, |sidebar| {
                sidebar.border_color(rgb(ui.edge))
            })
            .when(
                self.settings.pane_style.compact && sidebar_on_right,
                Styled::border_l_1,
            )
            .when(
                self.settings.pane_style.compact && !sidebar_on_right,
                Styled::border_r_1,
            )
            .child(self.pane_selector(width, w, cx))
            .child(list)
    }

    fn pane_selector(&self, width: f32, w: &Window, cx: &Context<Self>) -> Div {
        let inset = (WINDOW_CONTROLS_HEIGHT - metrics::BUTTON) / 2.;
        let right = self.settings.sidebar_on_right();

        let occupied = if right {
            FOCUS_CONTROLS_WIDTH + inset
        } else {
            titlebar::native_controls_width(w).max(inset)
        };

        let stack = width - occupied - inset < 3. * metrics::BUTTON_PITCH && occupied > inset;
        let edge = if stack { inset } else { occupied };
        let top = if stack {
            WINDOW_CONTROLS_HEIGHT + inset
        } else {
            metrics::BUTTON_INSET
        };

        div()
            .flex_shrink_0()
            .h(px(if stack {
                2. * WINDOW_CONTROLS_HEIGHT
            } else {
                WINDOW_CONTROLS_HEIGHT
            }))
            .pt(px(top))
            .pl(px(if right { inset } else { edge }))
            .pr(px(if right { edge } else { inset }))
            .child(self.tab_selector(cx).w_full())
    }
}

impl WorkspaceView {
    pub(crate) fn has_tab_drop_targets(&self) -> bool {
        self.tabs().len() > 1 || self.catalog().entries().nth(1).is_some()
    }

    fn pane_button(
        &self,
        settings: &Settings,
        id: PaneId,
        label: SharedString,
        draggable: bool,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        div()
            .id(("switch-pane", id.get()))
            .role(Role::Tab)
            .aria_label(format!("Focus pane · {label}"))
            .aria_selected(Some(id) == self.focused_display_pane())
            .cursor_pointer()
            .when(draggable, |button| {
                self.draggable_pane(settings.ui(), button, id, label, cx)
            })
            .on_press_unless(
                draggable,
                cx.listener(move |app, _, w, cx| {
                    app.focus.focus(w, cx);
                    app.sidebar.close_pane_list();
                    app.focus_id(id, cx);
                }),
            )
    }

    pub(crate) fn compact_pane_rail(
        &self,
        settings: &Settings,
        order: &[PaneId],
        width: i32,
        cx: &Context<Desktop>,
    ) -> Div {
        let ui = settings.ui();
        let focused = self.focused_display_pane();
        let can_move = self.has_tab_drop_targets();
        let mobile = metrics::TOUCH;
        let available =
            layout::logical_pixels(width) - if mobile { chrome::PANE_RAIL_HEIGHT } else { 0. };
        let visible = chrome::pane_page(available, order, focused);

        let target = |id, icon, label| {
            buttons::toolbar_button(ui, id, icon, label)
                .size(px(chrome::PANE_RAIL_BUTTON))
                .rounded_full()
        };

        let muted = self.marks(self.tabs().current().id).muted;
        let panes = div()
            .h(px(chrome::PANE_RAIL_BUTTON))
            .flex()
            .items_center()
            .rounded_full()
            .bg(rgb(ui.surface))
            .children(visible.panes.iter().map(|&id| {
                let block = self.block(id);
                let (icon, pane) = block.sidebar(self);
                let selected = Some(id) == focused;
                let label: SharedString = block.label().to_owned().into();

                self.pane_button(settings, id, label.clone(), can_move && pane.is_some(), cx)
                    .debug_selector(move || format!("compact-pane-{id}"))
                    .size(px(chrome::PANE_RAIL_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(buttons::tooltip(label, ui))
                    .child(chrome::pane_chip(
                        ui,
                        svg()
                            .path(icon)
                            .size(px(metrics::ICON))
                            .text_color(rgb(if selected {
                                readable_accent(ui.accent, ui.selection)
                            } else {
                                ui.muted
                            })),
                        selected,
                        pane.and_then(|pane| pane.indicator(ui, &settings.config.workspace, muted)),
                    ))
            }))
            .when(visible.overflow, |rail| {
                rail.child(
                    target("compact-more", "layout-grid", "Choose pane").on_press(cx.listener(
                        |app, _, w, cx| app.run(&Command::Action(Builtin::FindPane), w, cx),
                    )),
                )
            });

        chrome::pane_rail(ui)
            .when(mobile, |rail| {
                rail.child(
                    target("compact-keyboard", "keyboard", "Toggle keyboard")
                        .bg(rgb(ui.surface))
                        .on_press(|_, w, _| {
                            if w.insets().ime.bottom > px(0.) {
                                w.dismiss_virtual_keyboard();
                            } else {
                                w.request_virtual_keyboard();
                            }
                        }),
                )
            })
            .when(order.len() > 1 || can_move, |rail| rail.child(panes))
            .child(
                target("compact-new-pane", "plus", "New pane")
                    .bg(rgb(ui.surface))
                    .active(|style| style.bg(rgb(ui.selection)))
                    .on_press(cx.listener(|app, _, w, cx| {
                        app.run(&Command::Action(Builtin::NewTerminal), w, cx);
                    })),
            )
    }

    fn sidebar_pane(
        &self,
        settings: &Settings,
        id: PaneId,
        host: HostViewId,
        draggable: bool,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let ui = settings.ui();
        let muted = self.marks(self.tabs().current().id).muted;
        let block = self.block(id);
        let (icon, pane) = block.sidebar(self);
        let active = Some(id) == self.focused_display_pane();
        let detail = pane.map_or("", |pane| pane.activity_detail.as_str());
        let label: SharedString = block.label().to_owned().into();

        self.pane_button(settings, id, label.clone(), draggable, cx)
            .tooltip(buttons::tooltip(label.clone(), ui))
            .flex()
            .items_center()
            .mx(px(8.))
            .mb(px(2.))
            .min_h(px(if settings.pane_style.compact {
                27.
            } else {
                30.
            }))
            .px(px(8.))
            .py(px(4.))
            .rounded_lg()
            .gap_2()
            .when(active, |row| row.bg(rgb(ui.selection)))
            .when(!active, |row| row.hover(|style| style.bg(rgb(ui.surface))))
            .when(draggable, |row| {
                let app = cx.weak_entity();
                row.can_drop(move |value, _, cx| {
                    let Some(pane) = value.downcast_ref::<DraggedPane>() else {
                        return false;
                    };

                    pane.host == host
                        && app.upgrade().is_some_and(|app| {
                            let app = app.read(cx);
                            pane.tab == app.workspace.tabs().current().id
                                && app.workspace.can_swap_panes(pane.id, id)
                        })
                })
                .drag_over::<DraggedPane>(move |style, _, _, _| style.bg(rgb(ui.selection)))
                .on_drop(cx.listener(move |app, pane: &DraggedPane, _, cx| {
                    app.place_pane(pane.id, id, PanePlacement::Swap, cx);
                }))
            })
            .child(buttons::icon(
                icon,
                14.,
                if active {
                    readable_accent(ui.accent, ui.selection)
                } else {
                    ui.muted
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(rgb(if active { ui.title } else { ui.text }))
                    .child(div().truncate().child(label))
                    .when(!settings.pane_style.compact && !detail.is_empty(), |row| {
                        row.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(ui.muted))
                                .child(detail.to_owned()),
                        )
                    }),
            )
            .when_some(
                pane.and_then(|pane| pane.indicator(ui, &settings.config.workspace, muted)),
                |row, indicator| row.child(indicator.dot()),
            )
            .when(draggable, |row| {
                row.child(buttons::icon("grip-vertical", 12., ui.muted).cursor_move())
            })
    }
}
