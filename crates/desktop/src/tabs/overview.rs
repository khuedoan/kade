mod actions;
mod grid;
mod preview;
#[cfg(feature = "scene")]
mod probe;

use self::actions::Action;
use super::drag::DragLabel;
use super::list::ListedTab;
use crate::actions::Command;
use crate::blocks::preview::Target;
use crate::components::buttons;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::chrome::{self, metrics};
use crate::settings::Settings;
use crate::theme::Ui;
use crate::window::overlay::Overlay;
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Div, Keystroke, MouseButton, Role, ScrollStrategy, SharedString,
    Stateful, Toggled, UniformListScrollHandle, Window, div, px, rgb, svg, uniform_list,
};
use kade_config::commands::Builtin;
use kade_protocol::WindowId;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;
use uuid::Uuid;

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
    pressed: Option<(WindowId, Instant)>,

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
            pressed: None,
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

    pub(crate) fn render_tab_overview(&mut self, w: &Window, cx: &Context<Self>) -> Div {
        let ui = self.settings.ui();
        let (tabs, at) = self.workspace.overview_tabs(&self.overlay);
        let width = f32::from(w.viewport_size().width);
        let grid = grid::Grid::new(
            tabs.len(),
            width,
            f32::from(w.viewport_size().height) - WINDOW_CONTROLS_HEIGHT,
        );
        let columns = grid.columns;

        let view = self
            .overlay
            .tab_overview
            .as_mut()
            .expect("Only an open tab overview is rendered");
        let selection =
            actions::visible_selection(&mut view.marked, |target| tabs.contains(target));

        if view.revealed != Some((at, grid)) {
            view.scroll
                .scroll_to_item(at / columns, ScrollStrategy::Nearest);
            view.revealed = Some((at, grid));
        }
        let scroll = view.scroll.clone();

        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .text_sm()
            .bg(rgb(ui.chrome))
            .child(self.overview_header(selection.len(), w, cx));
        if tabs.is_empty() {
            return body.child(div().px_3().child("No tabs in this session"));
        }

        let previews = uniform_list(
            "tab-previews",
            grid.rows,
            cx.processor(move |app, range: Range<usize>, _, cx| {
                range
                    .map(|row| {
                        let start = row * columns;
                        let end = (start + columns).min(tabs.len());
                        let mut line = div().flex().w_full().h(px(grid.row_height));

                        for (offset, &target) in tabs[start..end].iter().enumerate() {
                            let Some(card) = app.workspace.overview_card(
                                &app.settings,
                                Card {
                                    target,
                                    slot: start + offset,
                                    selected: start + offset == at,
                                },
                                &selection,
                                cx,
                            ) else {
                                continue;
                            };
                            line = line.child(
                                div()
                                    .w(px(grid.cell_width))
                                    .h_full()
                                    .p(px(grid::CARD_INSET))
                                    .child(card),
                            );
                        }

                        line
                    })
                    .collect()
            }),
        )
        .track_scroll(&scroll)
        .size_full();

        body.child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .p(px(grid::INSET))
                .child(previews),
        )
    }

    fn overview_header(&self, marked: usize, w: &Window, cx: &Context<Self>) -> Div {
        use crate::components::chrome::Pressable as _;

        let ui = self.settings.ui();
        let width = f32::from(w.viewport_size().width);
        let compact = chrome::compact(Self::window_width(w));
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
                .size(px(WINDOW_CONTROLS_HEIGHT))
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
            .when(!compact && width >= hint_width, |header| {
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
                        buttons::toolbar_button(ui, "overview-new", "plus", "New tab")
                            .size(px(WINDOW_CONTROLS_HEIGHT))
                            .on_press(cx.listener(|app, _, w, cx| {
                                app.run(&Command::Action(Builtin::NewTab), w, cx);
                            })),
                    )
                },
            )
            .child(
                buttons::toolbar_button(ui, "overview-close", "x", "Close overview · Esc")
                    .size(px(WINDOW_CONTROLS_HEIGHT))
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

    fn overview_drop_target(
        card: Stateful<Div>,
        selection: &Rc<Vec<WindowId>>,
        target: WindowId,
        ui: Ui,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let selection = Rc::clone(selection);
        let app = cx.weak_entity();

        card.can_drop(move |item, _, cx| {
            item.downcast_ref::<DraggedSelection>().is_some_and(|drag| {
                drag.can_drop(&selection, target)
                    && app.upgrade().is_some_and(|app| {
                        app.read(cx)
                            .workspace
                            .reorder_target(&selection, target)
                            .is_some()
                    })
            })
        })
        .drag_over::<DraggedSelection>(move |style, _, _, _| {
            style.bg(rgb(ui.selection)).border_color(rgb(ui.accent))
        })
        .on_drop(cx.listener(move |app, drag: &DraggedSelection, _, cx| {
            app.workspace
                .drop_overview_tabs(&app.overlay, &mut app.feedback, drag, target, cx);
        }))
    }

    fn overview_preview(
        &self,
        display: &ListedTab<'_>,
        ui: Ui,
        cx: &Context<Desktop>,
    ) -> Option<AnyElement> {
        let focused = display
            .index
            .and_then(|index| self.tabs()[index].layout.focused())
            .map(|id| self.file_panes().focused(id));
        Some(match focused {
            Some(Target::Terminal(id)) => {
                preview::terminal(display.target, id, cx).into_any_element()
            }
            Some(Target::File(id)) => {
                let file = self.file_panes().get(id)?;
                file.selected()
                    .view
                    .snapshot(cx)
                    .body(ui, file.label(), &gpui::ScrollHandle::new())
                    .overflow_hidden()
                    .into_any_element()
            }
            None => preview::on_host(ui, display.directory).into_any_element(),
        })
    }

    fn overview_card(
        &self,
        settings: &Settings,
        Card {
            target,
            slot,
            selected,
        }: Card,
        selection: &Rc<Vec<WindowId>>,
        cx: &Context<Desktop>,
    ) -> Option<Div> {
        let ui = settings.ui();
        let display = self.listed_tab(settings, target)?;
        let preview = self.overview_preview(&display, ui, cx)?;
        let marked = selection.contains(&target);
        let (label, title) = self.overview_title(settings, display);
        let selecting = !selection.is_empty();
        let mark = selecting.then(|| mark_button(ui, target, slot, &label, marked, cx));

        let card = div()
            .id(Uuid::from_u128(target.0.get()))
            .debug_selector(move || format!("overview-tab-{slot}"))
            .role(Role::Button)
            .aria_label(label)
            .when(target == self.tabs().current().id, |card| {
                card.aria_description("Current tab")
            })
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .cursor_pointer()
            .rounded(px(metrics::PANE_RADIUS))
            .px(px(grid::CARD_INSET))
            .pb(px(grid::CARD_INSET))
            .bg(rgb(ui.surface))
            .border_1()
            .border_color(rgb(ui.edge))
            .when(marked, |card| {
                card.bg(rgb(ui.selection)).aria_description("Selected")
            })
            .when(selected, |card| {
                card.aria_active_descendant().border_color(rgb(ui.accent))
            })
            .when(!selected, |card| {
                card.hover(|style| style.border_color(rgb(ui.muted)))
            })
            .child(title)
            .child(preview)
            .when(marked && self.catalog().connected(), |card| {
                let drag = DraggedSelection {
                    key: target,
                    marked: Rc::clone(selection),
                };
                card.on_drag(drag, move |drag, _, _, cx| {
                    cx.new(|_| DragLabel(format!("{} selected", drag.marked.len()).into(), ui))
                })
            })
            .when(!marked, |card| {
                Self::overview_drop_target(card, selection, target, ui, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, _, _, cx| {
                    if let Some(view) = &mut app.overlay.tab_overview {
                        view.pressed = Some((target, cx.background_executor().now()));
                    }
                }),
            )
            .on_click(cx.listener(move |app, event: &ClickEvent, w, cx| {
                let pressed = app
                    .overlay
                    .tab_overview
                    .as_mut()
                    .and_then(|view| view.pressed.take());
                let held = matches!(event, ClickEvent::Mouse(_))
                    && pressed.is_some_and(|(id, start)| {
                        id == target
                            && cx.background_executor().now().duration_since(start)
                                >= gpui::GestureTuning::default().long_press_duration
                    });
                if selecting
                    || held
                    || matches!(event, ClickEvent::Mouse(mouse)
                    if mouse.down.modifiers.control || mouse.down.modifiers.platform)
                {
                    app.overlay.mark_overview_tab(target, slot);
                    cx.notify();
                } else {
                    app.run(&Command::OpenTab(target), w, cx);
                }
            }));

        Some(
            div()
                .relative()
                .size_full()
                .child(card)
                .child(hold_to_mark(target, slot, cx))
                .children(mark),
        )
    }
}

fn hold_to_mark(target: WindowId, slot: usize, cx: &Context<Desktop>) -> impl IntoElement + use<> {
    let mark = cx.listener(move |app, _: &gpui::LongPressEvent, w, cx| {
        if app.overlay.close_review.is_none() {
            w.prevent_default();
            cx.stop_propagation();
            app.overlay.mark_overview_tab(target, slot);
            cx.notify();
        }
    });
    gpui::canvas(
        |bounds, w, _| w.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, w, _| {
            w.on_mouse_event(move |event: &gpui::LongPressEvent, phase, w, cx| {
                if phase.bubble()
                    && event.phase == gpui::TouchPhase::Started
                    && hitbox.is_hovered(w)
                {
                    mark(event, w, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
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
                .size(px(metrics::ICON - 2.))
                .border_1()
                .border_color(rgb(if marked { ui.accent } else { ui.muted }))
                .rounded_sm()
                .when(marked, |box_| {
                    box_.child(
                        svg()
                            .path("check")
                            .size(px(metrics::ICON - 4.))
                            .text_color(rgb(ui.accent)),
                    )
                }),
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.overlay.mark_overview_tab(target, slot);
            cx.notify();
        }))
}
