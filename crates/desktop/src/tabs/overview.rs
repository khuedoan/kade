mod actions;
mod grid;
mod preview;
#[cfg(feature = "scene")]
mod probe;

use self::actions::Action;
use super::drag::DragLabel;
use super::list::ListedTab;
use crate::actions::Command;
use crate::components::buttons;
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::settings::Settings;
use crate::theme::Ui;
use crate::window::overlay::Overlay;
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{
    ClickEvent, Div, Keystroke, MouseButton, Role, ScrollStrategy, SharedString, Stateful, Toggled,
    UniformListScrollHandle, Window, div, px, rgb, svg, uniform_list,
};
use kade_config::commands::Builtin;
use kade_protocol::WindowId;
use std::rc::Rc;

struct DraggedSelection {
    key: WindowId,
    marked: Rc<Vec<WindowId>>,
}

impl DraggedSelection {
    fn can_drop(&self, current: &Rc<Vec<WindowId>>, target: WindowId) -> bool {
        Rc::ptr_eq(&self.marked, current) && !current.contains(&target)
    }
}

/// One tab in the grid, in display order.
struct Card {
    target: WindowId,
    slot: usize,
    selected: bool,
}

pub(crate) struct Overview {
    selected: WindowId,
    marked: Rc<Vec<WindowId>>,

    scroll: UniformListScrollHandle,
    revealed: Option<(usize, grid::Grid)>,
    #[cfg(feature = "scene")]
    paints: probe::Paints,
}

impl Desktop {
    pub(crate) fn open_tab_overview(&mut self) {
        self.input.cancel_startup_input();
        self.cancel_pane_drag();
        self.grid.pane_clock.cancel();

        self.overlay.tab_overview = Some(Overview {
            selected: self.workspace.tabs().current().id,
            marked: Rc::default(),
            scroll: UniformListScrollHandle::default(),
            revealed: None,
            #[cfg(feature = "scene")]
            paints: probe::Paints::default(),
        });
    }

    pub(crate) fn overview_key(&mut self, key: &Keystroke, w: &Window, cx: &mut Context<Self>) {
        if key.key == "escape" {
            self.overlay.tab_overview = None;
        } else if let Some(action) = Action::from_key(key) {
            self.overview_action(action, cx);
        } else {
            let (tabs, at) = self.workspace.overview_tabs(&self.overlay);
            let Some(&target) = tabs.get(at) else {
                return;
            };

            match key.key.as_str() {
                "space" => self.overlay.mark_overview_tab(target, at),
                "enter" => self.run(&Command::OpenTab(target), w, cx),
                _ => {
                    let columns = grid::columns(tabs.len(), w.viewport_size().width.into());
                    let Some(next) = grid::navigate(at, tabs.len(), columns, key) else {
                        return;
                    };

                    if let Some(view) = &mut self.overlay.tab_overview {
                        view.selected = tabs[next];
                        view.revealed = None;
                    }
                }
            }
        }

        cx.notify();
    }

    fn overview_header(&self, marked: usize, w: &Window, cx: &Context<Self>) -> Div {
        use crate::components::chrome::Pressable as _;

        let ui = self.settings.ui();
        let width = f32::from(w.viewport_size().width);
        let (title, hint, hint_width) = if marked == 0 {
            ("Tabs".to_owned(), "Space to mark a tab", 390.)
        } else {
            (
                format!("{marked} selected"),
                "M mute    R read    U unread",
                800.,
            )
        };

        let button = |action, id, icon, label: &str, key: &str| {
            let hint = buttons::shortcut_label(key, cx.platform_info().os);
            buttons::toolbar_button(ui, id, icon, format!("{label} · {hint}"))
                .on_press(cx.listener(move |app, _, _, cx| app.overview_action(action, cx)))
        };

        div()
            .h(px(WINDOW_CONTROLS_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_3()
            .when(cfg!(target_os = "macos"), |bar| {
                bar.pl(px(titlebar::native_controls_width(w).max(12.)))
                    .on_mouse_down(MouseButton::Left, titlebar::titlebar_press)
            })
            .gap_2()
            .child(div().flex_1().text_color(rgb(ui.title)).child(title))
            .when(width >= hint_width, |header| {
                header.child(div().text_xs().text_color(rgb(ui.muted)).child(hint))
            })
            .when(
                marked > 0 && self.workspace.catalog().connected(),
                |header| {
                    header
                        .child(button(
                            Action::Left,
                            "overview-left",
                            "chevron-left",
                            "Move selected tabs left",
                            "Alt Left",
                        ))
                        .child(button(
                            Action::Right,
                            "overview-right",
                            "chevron-right",
                            "Move selected tabs right",
                            "Alt Right",
                        ))
                        .when(self.workspace.catalog().can_group_sessions(), |header| {
                            header.child(button(
                                Action::Session,
                                "overview-session",
                                "layers",
                                "Move selected tabs to a session",
                                "S",
                            ))
                        })
                        .child(button(
                            Action::Close,
                            "overview-remove",
                            "minus",
                            "Close selected tabs",
                            "Delete",
                        ))
                },
            )
            .when(
                marked == 0 && self.can_run(&Command::Action(Builtin::NewTab), w),
                |header| {
                    header.child(
                        buttons::toolbar_button(ui, "overview-new", "plus", "New tab").on_press(
                            cx.listener(|app, _, w, cx| {
                                app.run(&Command::Action(Builtin::NewTab), w, cx);
                            }),
                        ),
                    )
                },
            )
            .child(
                buttons::toolbar_button(ui, "overview-close", "x", "Close overview · Esc")
                    .on_press(cx.listener(|app, _, _, cx| {
                        app.overlay.tab_overview = None;
                        cx.notify();
                    })),
            )
    }
}

impl WorkspaceView {
    fn overview_tabs(&self, overlay: &Overlay) -> (Vec<WindowId>, usize) {
        let tabs: Vec<_> = self.listed_ids(self.preferences().session_scope).collect();
        let selected = overlay.tab_overview.as_ref().map(|view| view.selected);
        let at = grid::selected_index(&tabs, selected, self.tabs().current().id);
        (tabs, at)
    }

    fn overview_title(&self, settings: &Settings, display: ListedTab<'_>) -> (SharedString, Div) {
        let ui = settings.ui();
        let marks = self.marks(display.target);
        let title = display.label;
        let label: SharedString = if title != display.name
            && self
                .listed_ids(self.preferences().session_scope)
                .any(|other| {
                    other != display.target && self.tab_action_label(settings, other) == Some(title)
                }) {
            format!("{} · {title}", display.name).into()
        } else {
            title.to_owned().into()
        };

        let title = div()
            .h(px(metrics::HEADER_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .pl_1()
            .pr(px(28.))
            .text_size(px(metrics::LABEL))
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(rgb(ui.title))
                    .child(label.clone()),
            )
            .when(marks.muted, |title| {
                title.child(div().text_xs().text_color(rgb(ui.muted)).child("Muted"))
            })
            .when(marks.unread, |title| {
                title.child(div().size(px(6.)).rounded_full().bg(rgb(ui.accent)))
            });

        (label, title)
    }
}

fn mark_button(
    ui: Ui,
    target: WindowId,
    slot: usize,
    label: &str,
    marked: bool,
    cx: &Context<Desktop>,
) -> Stateful<Div> {
    div()
        .id(("overview-mark", slot))
        .debug_selector(move || format!("overview-mark-{slot}"))
        .role(Role::CheckBox)
        .occlude()
        .aria_label(format!("Select {label}"))
        .aria_toggled(if marked {
            Toggled::True
        } else {
            Toggled::False
        })
        .absolute()
        .top(px(5.))
        .right(px(5.))
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .rounded_md()
        .hover(|style| style.bg(rgb(ui.canvas)))
        .child(
            div()
                .size(px(14.))
                .border_1()
                .border_color(rgb(if marked { ui.accent } else { ui.muted }))
                .rounded_sm()
                .when(marked, |box_| {
                    box_.child(svg().path("check").size(px(12.)).text_color(rgb(ui.accent)))
                }),
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.overlay.mark_overview_tab(target, slot);
            cx.notify();
        }))
}
