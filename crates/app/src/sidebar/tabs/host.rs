use super::controls::{self, ROW_BUTTON};
use super::sections::Disclosure;
use crate::components::chrome::metrics;
use crate::components::{buttons, chrome};
use crate::hosts::HostViewId;
use crate::tabs::drag::DragLabel;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, FontWeight, Role, SharedString, Stateful, WeakEntity, div, px, rgb};

struct DraggedHost(HostViewId);

fn grip(ui: Ui, id: HostViewId, label: SharedString, replaces_icon: bool) -> Stateful<Div> {
    buttons::toolbar_button(ui, "drag-host", "grip-vertical", "Drag to reorder host")
        .size(px(ROW_BUTTON))
        .flex_shrink_0()
        .cursor_move()
        .when(replaces_icon, |grip| {
            grip.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .absolute()
                .left(px(metrics::tab_icon_padding(ROW_BUTTON, 0.)))
                .opacity(0.)
                .group_hover("host-header", |style| style.opacity(1.))
        })
        .on_drag(DraggedHost(id), move |_, _, _, cx| {
            cx.new(|_| DragLabel(label.clone(), ui))
        })
}

#[derive(PartialEq)]
pub(super) struct Header {
    pub(super) view: WeakEntity<Desktop>,
    pub(super) ui: Ui,
    pub(super) icons: bool,
    pub(super) name: String,
    icon: &'static str,
    disclosure: Option<Disclosure>,
    can_reorder: bool,
}

impl Header {
    pub(super) fn new(
        app: &Desktop,
        view: WeakEntity<Desktop>,
        name: String,
        can_reorder: bool,
        disclosure: Option<Disclosure>,
    ) -> Self {
        Self {
            view,
            ui: chrome::sidebar_colors(app.settings.ui()),
            icons: app.settings.config.workspace.tab_icons,
            name: if app.workspace.host().access_denied() {
                format!("{name} · Pair again")
            } else if !app.workspace.catalog().connected() {
                format!("{name} · Offline")
            } else {
                name
            },
            icon: if app.workspace.host().is_remote() {
                "server"
            } else {
                "laptop"
            },
            disclosure,
            can_reorder,
        }
    }

    pub(super) fn render(&self, cx: &Context<Desktop>) -> Stateful<Div> {
        use crate::components::chrome::Pressable as _;

        let id = HostViewId::weak(&self.view);
        let ui = self.ui;
        let icon = self.icon;
        let can_reorder = self.can_reorder;

        let show_icon = self.icons;
        let name = SharedString::from(self.name.clone());
        let handle = can_reorder.then(|| grip(ui, id, name.clone(), show_icon));

        let (before, after) = if show_icon {
            (None, handle)
        } else {
            (handle, None)
        };

        div()
            .id("host-header")
            .group("host-header")
            .relative()
            .flex()
            .flex_row_reverse()
            .items_center()
            .rounded_full()
            .when_some(self.disclosure, |row, state| {
                row.child(
                    controls::toggle(ui, state, "host-header").on_press(cx.listener(
                        move |app, _, _, cx| {
                            app.toggle_sidebar_group(id, None, cx);
                        },
                    )),
                )
            })
            .children(before)
            .child(
                div()
                    .id("switch-host")
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(9.))
                    .h(px(metrics::BUTTON))
                    .px(px(5.))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(metrics::LABEL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.text))
                    .hover(|row| row.bg(rgb(ui.surface)))
                    .map(|label| {
                        let inset = if show_icon {
                            metrics::tab_icon_padding(metrics::ICON, 0.)
                        } else {
                            metrics::TEXT_INSET
                        };

                        label
                            .pl(px(inset))
                            .pr(px(metrics::STEP))
                            .gap(px(metrics::tab_label_gap(metrics::ICON)))
                            .text_color(rgb(ui.muted))
                    })
                    .when(show_icon, |row| {
                        row.child(
                            buttons::icon(icon, metrics::ICON, ui.muted)
                                .flex_shrink_0()
                                .when(can_reorder, |icon| {
                                    icon.group_hover("host-header", |style| style.opacity(0.))
                                }),
                        )
                    })
                    .child(div().truncate().child(name.clone()))
                    .tooltip(buttons::tooltip(name, ui))
                    .on_press(cx.listener(move |app, _, w, cx| {
                        app.workspace.remember_focus(&app.machines, w, cx);
                        app.overlay
                            .finish_sidebar_filter(&mut app.workspace, &mut app.input, cx);
                        app.machines
                            .switch_host(&mut app.workspace, &mut app.input, id, w, cx);
                    })),
            )
            .children(after)
            .when(can_reorder, |row| {
                row.can_drop(move |drag, _, _| {
                    drag.downcast_ref::<DraggedHost>()
                        .is_some_and(|host| host.0 != id)
                })
                .drag_over::<DraggedHost>(move |row, _, _, _| row.bg(rgb(ui.selection)))
                .on_drop(cx.listener(move |app, host: &DraggedHost, _, cx| {
                    app.machines.reorder_hosts(&app.workspace, host.0, id, cx);
                    cx.notify();
                }))
            })
    }
}
