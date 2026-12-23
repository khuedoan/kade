use crate::actions::{Command, Page, Palette, SidebarMenu};
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::{BUTTON, WINDOW_CONTROLS_HEIGHT};
use crate::components::{buttons, chrome, navigation};
use crate::window::{Desktop, titlebar};
use gpui::prelude::*;
use gpui::{
    ClickEvent, Div, HoverListenerMode, MouseButton, MouseDownEvent, Pixels, Point, Role, Stateful,
    Window, div, px, rgb,
};
use kade_config::commands::Builtin;

pub(crate) const FOCUS_CONTROLS_WIDTH: f32 =
    metrics::HEADER_CENTER + metrics::BUTTON_PITCH + metrics::HEADER_CENTER;

const TOOLBAR_PADDING: f32 = metrics::BUTTON_INSET;

impl Desktop {
    pub(crate) fn tab_selector(&self, cx: &Context<Self>) -> Stateful<Div> {
        let ui = self.settings.ui();
        let workspace = self.workspace.tabs().current();
        let label = if self.workspace.active_tab_in_scope() {
            self.workspace.tab_label(&self.settings, workspace)
        } else {
            self.workspace
                .preferences()
                .session_scope
                .and_then(|id| self.workspace.catalog().session_name(id))
                .unwrap_or("Session")
        };

        let attention = self
            .workspace
            .other_tab_attention(&self.settings)
            .and_then(|activity| self.settings.tab_activity_indicator(ui, activity));
        let hint = if attention.is_some() {
            "Another tab needs attention"
        } else {
            "Switch tab"
        };

        div()
            .id("tab-selector")
            .debug_selector(|| "tab-selector".to_owned())
            .role(Role::Button)
            .aria_label(format!("Switch tab · {label}"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .h(px(BUTTON))
            .min_w_0()
            .px(px(8.))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .bg(rgb(ui.surface))
            .hover(|style| style.bg(rgb(ui.selection)))
            .text_sm()
            .text_color(rgb(ui.title))
            .map(
                self.input
                    .tool_hint(ui, hint, Builtin::SwitchTab, cx.platform_info().os),
            )
            .on_drag_move(cx.listener(Self::open_pane_drop_picker))
            .on_click(cx.listener(|app, event: &ClickEvent, w, cx| {
                if let ClickEvent::Mouse(mouse) = event {
                    let delta = mouse.up.position - mouse.down.position;
                    if delta.x.abs() >= px(40.) {
                        if delta.x.abs() > delta.y.abs() * 1.5 {
                            let action = if delta.x < px(0.) {
                                Builtin::NextTab
                            } else {
                                Builtin::PreviousTab
                            };
                            app.run(&action.into(), w, cx);
                        }
                        return;
                    }
                }

                app.run(&Command::Action(Builtin::SwitchTab), w, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|app, event: &MouseDownEvent, _, cx| {
                    if app.workspace.active_tab_in_scope() {
                        let tab = app.workspace.tabs().current().id;
                        app.overlay.open_tab_actions(
                            &mut app.workspace,
                            &mut app.input,
                            tab,
                            event.position,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .child(div().min_w_0().flex_1().truncate().child(label.to_owned()))
            .when_some(
                self.settings.tab_activity_indicator(
                    ui,
                    self.workspace.tab_activity(&self.settings, workspace).state,
                ),
                |row, indicator| row.child(indicator.dot()),
            )
            .child(chrome::tab_chevron(ui, attention))
    }
}
