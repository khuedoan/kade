use crate::actions::{Command, Page, Palette, SidebarMenu};
use crate::components::buttons::Tool;
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::{BUTTON, WINDOW_CONTROLS_HEIGHT};
use crate::components::{buttons, chrome, navigation};
use crate::layout;
use crate::sidebar::FocusMode;
use crate::theme::Ui;
use crate::window::{Desktop, titlebar};
use gpui::prelude::*;
use gpui::{
    ClickEvent, Div, HoverListenerMode, MouseButton, MouseDownEvent, Pixels, Point, Role, Stateful,
    Window, div, px, rgb,
};
use kade_config::SidebarPosition;
use kade_config::commands::Builtin;

pub(crate) const FOCUS_CONTROLS_WIDTH: f32 =
    metrics::HEADER_CENTER + metrics::BUTTON_PITCH + metrics::HEADER_CENTER;

fn focus_title_insets(native: f32) -> (f32, f32) {
    (native, FOCUS_CONTROLS_WIDTH + metrics::BUTTON_GAP)
}

fn sidebar_slots(width: f32, inset: f32) -> usize {
    let space = width - inset - BUTTON - metrics::BUTTON_INSET;
    navigation::slots(space + metrics::SIDEBAR_GAP, metrics::SIDEBAR_PITCH).max(1)
}

fn toolbar_tools(slots: usize, zoomed: bool, dock: Option<SidebarPosition>) -> [Option<Tool>; 4] {
    let restore = zoomed && (dock.is_none() || slots >= 3);

    let mut tools = [
        (slots >= 3 + usize::from(restore)).then_some(Tool::Activity),
        restore.then_some(Tool::Restore),
        Some(Tool::Commands {
            overflow: slots < 2,
        }),
        (slots >= 2).then_some(Tool::NewTab),
    ];

    if dock == Some(SidebarPosition::Right) {
        tools.reverse();
    }

    tools
}

fn hidden_actions(shown: [Option<Tool>; 4], zoomed: bool) -> impl Iterator<Item = Tool> {
    toolbar_tools(4, zoomed, None)
        .into_iter()
        .flatten()
        .filter(move |tool| matches!(tool, Tool::Commands { .. }) || !shown.contains(&Some(*tool)))
}

const TOOLBAR_PADDING: f32 = if metrics::TOUCH {
    metrics::TEXT_INSET
} else {
    metrics::BUTTON_INSET
};

impl Desktop {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "GPUI passes hover events to listeners by reference"
    )]
    fn reveal_edge_controls(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.edge_controls_visible != *hovered {
            self.sidebar.edge_controls_visible = *hovered;
            cx.notify();
        }
    }

    pub(super) fn workspace_sidebar_control(
        &self,
        window_width: i32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let ui = self.settings.ui();
        let hover_only = self
            .settings
            .config
            .workspace
            .reveal_toolbar_on_hover
            .unwrap_or_else(|| {
                !self.sidebar.tabs_open() && !self.settings.pane_style.collapsed_pane_headers
            });
        let visible = !hover_only || self.sidebar.edge_controls_visible;

        let inset = titlebar::sidebar_button_inset(window, self.settings.sidebar_on_right());
        let button_top = metrics::BUTTON_INSET;

        let control = div().id("workspace-sidebar-control").absolute().top_0();
        let control = if self.settings.sidebar_on_right() {
            let panel_width = if self.docked_sidebar_width(window_width, cx) == 0 {
                self.panel_width(window_width, cx)
            } else {
                0
            };
            control.right(px(inset + layout::logical_pixels(panel_width)))
        } else {
            control.left(px(inset))
        };

        control
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .w(px(BUTTON))
            .h(px(if visible { button_top + BUTTON } else { 12. }))
            .on_hover(cx.listener(Self::reveal_edge_controls))
            .when(!self.sidebar.tabs_open(), |control| {
                control.on_drag_move(cx.listener(Self::open_pane_drop_picker))
            })
            .when(visible, |control| {
                control.block_mouse_except_scroll().child(
                    self.tool_button(
                        ui,
                        Tool::Sidebar {
                            open: self.sidebar.tabs_open(),
                        },
                        cx,
                    )
                    .absolute()
                    .top(px(button_top))
                    .size(px(BUTTON))
                    .when(hover_only, |button| button.bg(rgb(ui.chrome))),
                )
            })
    }

    pub(crate) fn focus_title_controls(window: &Window) -> (f32, f32) {
        focus_title_insets(titlebar::native_controls_width(window))
    }

    pub(super) fn focus_controls(&self, cx: &Context<Self>) -> Stateful<Div> {
        let ui = self.settings.ui();

        let in_header =
            self.workspace.focus_sidebar_open(&self.sidebar) && self.settings.sidebar_on_right();
        let visible = in_header
            || self.sidebar.edge_controls_visible
            || !self
                .settings
                .config
                .workspace
                .reveal_toolbar_on_hover
                .unwrap_or(true);
        let height = if visible {
            WINDOW_CONTROLS_HEIGHT
        } else {
            3. * metrics::STEP
        };

        div()
            .id("edge-controls")
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .absolute()
            .top_0()
            .right_0()
            .w(px(FOCUS_CONTROLS_WIDTH))
            .h(px(height))
            .on_hover(cx.listener(Self::reveal_edge_controls))
            .when(visible, |controls| {
                controls
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(metrics::BUTTON_GAP))
                    .map(|row| {
                        let border = if in_header { 0. } else { metrics::BORDER };
                        let (top, bottom) =
                            metrics::header_padding(WINDOW_CONTROLS_HEIGHT - border);
                        row.pt(px(top))
                            .pb(px(bottom))
                            .justify_end()
                            .pr(px(metrics::BUTTON_INSET))
                    })
                    .when(!in_header, |controls| {
                        controls
                            .rounded_bl_lg()
                            .border_l_1()
                            .border_b_1()
                            .border_color(rgb(ui.edge))
                            .bg(rgb(ui.chrome))
                    })
                    .child(self.tool_button(
                        ui,
                        Tool::Sidebar {
                            open: self.sidebar.focus_mode() == Some(FocusMode::Sidebar),
                        },
                        cx,
                    ))
                    .child(self.tool_button(ui, Tool::ExitFocus, cx))
            })
    }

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

        let mobile = metrics::TOUCH;
        let pane = self
            .workspace
            .focused_display_pane()
            .filter(|_| mobile && self.workspace.active_tab_in_scope())
            .map(|id| self.workspace.block(id).label().to_owned())
            .filter(|title| !title.is_empty() && title != label);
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
            .when(mobile, |row| row.bg(rgb(ui.chrome)).line_height(px(20.)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .when(mobile && pane.is_none(), |col| {
                        col.font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .when(mobile && pane.is_some(), |col| {
                        col.text_size(px(metrics::CAPTION))
                    })
                    .when_some(pane, |col, title| {
                        col.child(
                            div()
                                .truncate()
                                .text_size(px(metrics::LABEL))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .when(mobile, |text| text.text_color(rgb(ui.text)))
                            .child(label.to_owned()),
                    ),
            )
            .when_some(
                self.settings.tab_activity_indicator(
                    ui,
                    self.workspace.tab_activity(&self.settings, workspace).state,
                ),
                |row, indicator| row.child(indicator.dot()),
            )
            .child(chrome::tab_chevron(ui, attention))
    }

    fn toolbar_slots(
        &self,
        sidebar_width: Option<i32>,
        window: &Window,
        show_window_controls: bool,
        window_controls: &mut gpui::WindowControls,
    ) -> usize {
        sidebar_width.map_or(0, |width| {
            let inset = titlebar::sidebar_button_inset(window, self.settings.sidebar_on_right());
            if !show_window_controls {
                return sidebar_slots(layout::logical_pixels(width), inset);
            }

            let drag = 12. + metrics::STEP;
            let mut count = sidebar_slots(layout::logical_pixels(width) - drag, inset);

            window_controls.maximize &= count > 1;
            window_controls.minimize &= count > 1 + usize::from(window_controls.maximize);
            count -= usize::from(window_controls.minimize) + usize::from(window_controls.maximize);

            count
        })
    }

    fn sidebar_action(
        &self,
        ui: Ui,
        tool: Tool,
        tools: [Option<Tool>; 4],
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        use crate::components::chrome::Pressable as _;

        if !matches!(tool, Tool::Commands { .. }) || tools.contains(&Some(Tool::Activity)) {
            return self.tool_button(ui, tool, cx);
        }

        let more = buttons::toolbar_button(ui, "more", "ellipsis", "More");
        self.activity_button(more, ui, cx).on_press(cx.listener(
            move |app, anchor: &Option<Point<Pixels>>, w, cx| {
                let zoomed = app.workspace.layout().zoomed() && app.workspace.layout().has_splits();
                let actions = hidden_actions(tools, zoomed)
                    .map(|tool| {
                        let details = app.tool_details(tool, cx);
                        (Command::from(details.action), details.label, "")
                    })
                    .collect();

                let origin = anchor.unwrap_or_else(|| w.mouse_position());
                app.workspace.remember_focus(&app.machines, w, cx);
                app.overlay.open_palette(
                    &mut app.workspace,
                    &mut app.input,
                    Palette::new(Page::SidebarActions {
                        anchor: gpui::point(origin.x - px(BUTTON / 2.), origin.y + px(BUTTON / 2.)),
                        menu: SidebarMenu::Tools(actions),
                    }),
                );
                cx.notify();
            },
        ))
    }

    pub(super) fn toolbar(
        &self,
        sidebar_width: Option<i32>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let show_window_controls = titlebar::show_controls(window);
        let docked = sidebar_width.is_some();
        let mut window_controls = titlebar::controls(window);

        let can_restore = self.workspace.layout().zoomed() && self.workspace.layout().has_splits();
        let slots = self.toolbar_slots(
            sidebar_width,
            window,
            show_window_controls,
            &mut window_controls,
        );
        let dock = docked.then_some(self.settings.config.workspace.sidebar_position);
        let tools = toolbar_tools(slots, can_restore, dock);

        let height = if docked {
            WINDOW_CONTROLS_HEIGHT
        } else {
            chrome::COMPACT_TOOLBAR_HEIGHT
        };
        let bar = if docked {
            div().h(px(WINDOW_CONTROLS_HEIGHT))
        } else {
            chrome::compact_toolbar(ui)
        };

        let mobile = !docked && metrics::TOUCH;
        let (top, bottom) = if mobile {
            (0., 0.)
        } else {
            metrics::header_padding(height)
        };
        bar.flex_shrink_0()
            .px(px(TOOLBAR_PADDING))
            .when(cfg!(target_os = "macos"), |bar| {
                bar.when(!docked, |bar| {
                    bar.pl(px(
                        titlebar::native_controls_width(window).max(TOOLBAR_PADDING)
                    ))
                })
                .on_mouse_down(MouseButton::Left, titlebar::titlebar_press)
            })
            .pt(px(top))
            .pb(px(bottom))
            .bg(rgb(ui.chrome))
            .items_center()
            .flex()
            .when(docked && self.settings.sidebar_on_right(), |bar| {
                bar.flex_row_reverse()
            })
            .justify_between()
            .gap(px(metrics::BUTTON_GAP))
            .when(show_window_controls && docked, |bar| {
                bar.gap_1().child(titlebar::buttons(
                    ui,
                    window,
                    window_controls,
                    Some(self.settings.config.workspace.sidebar_position),
                ))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(mobile || self.sidebar.compact_open, |el| {
                        use chrome::Pressable as _;
                        let (icon, label) = if self.sidebar.compact_open {
                            ("x", "Close sidebar")
                        } else {
                            ("chevron-left", "Show machines and tabs")
                        };
                        el.gap_0().child(
                            buttons::toolbar_button(ui, "compact-sidebar", icon, label)
                                .size(px(metrics::TOUCH_TARGET))
                                .flex_shrink_0()
                                .bg(rgb(ui.surface))
                                .on_press(
                                    cx.listener(|app, _, w, cx| app.toggle_compact_sidebar(w, cx)),
                                ),
                        )
                    })
                    .when(!docked, |el| {
                        el.child(
                            self.tab_selector(cx)
                                .w_full()
                                .min_w(px(titlebar::SELECTOR_MIN))
                                .when(!mobile, |selector| selector.max_w(px(180.))),
                        )
                    })
                    .when(show_window_controls, |el| {
                        el.h_full().child(titlebar::drag_area(window))
                    }),
            )
            .child(
                buttons::sidebar_group()
                    .when(!docked, |row| row.gap(px(metrics::STEP)))
                    .children(tools.into_iter().flatten().map(|tool| {
                        if docked {
                            self.sidebar_action(ui, tool, tools, cx)
                        } else {
                            self.tool_button(ui, tool, cx)
                                .when(mobile, |button| button.bg(rgb(ui.surface)))
                        }
                    }))
                    .when(show_window_controls && !docked, |el| {
                        el.child(titlebar::buttons(ui, window, window_controls, None))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::WORKSPACE_SIDEBAR_WIDTH;

    #[test]
    fn the_hover_header_clears_focus_buttons_on_either_side() {
        let right = FOCUS_CONTROLS_WIDTH + metrics::BUTTON_GAP;

        assert_eq!(focus_title_insets(0.), (0., right));

        {
            let (left, end) = focus_title_insets(titlebar::AFTER_LIGHTS);
            assert_eq!(left, titlebar::AFTER_LIGHTS);
            assert_eq!(end, right);

            let minimum = metrics::PANE_BUTTON + metrics::ACTIVITY_DOT + metrics::STEP;
            assert!(titlebar::MIN_WIDTH - left - end >= minimum);
        }
    }

    #[test]
    fn compact_and_docked_controls_share_the_title_center() {
        for height in [
            WINDOW_CONTROLS_HEIGHT,
            WINDOW_CONTROLS_HEIGHT - metrics::BORDER,
            chrome::COMPACT_TOOLBAR_HEIGHT,
        ] {
            let (top, bottom) = metrics::header_padding(height);
            assert_eq!((height + top - bottom) / 2., metrics::HEADER_CENTER);
            assert!(height - top - bottom >= BUTTON);
        }
    }

    #[test]
    fn compact_selector_clears_restore_and_commands_at_the_minimum_mac_width() {
        let controls = toolbar_tools(0, true, None);
        let count = u8::try_from(controls.into_iter().flatten().count()).unwrap();
        assert_eq!(count, 2);

        let occupied = f32::from(count).mul_add(BUTTON, metrics::STEP) + metrics::BUTTON_INSET;

        for width in [titlebar::MIN_WIDTH, 240.] {
            let space = width - occupied - titlebar::AFTER_LIGHTS - metrics::BUTTON_GAP;
            assert!(space >= titlebar::SELECTOR_MIN);
        }
    }

    #[test]
    fn default_toolbar_keeps_an_independent_gap_after_the_toggle() {
        let width = layout::logical_pixels(WORKSPACE_SIDEBAR_WIDTH);
        let toggle = titlebar::AFTER_LIGHTS;
        assert_eq!(sidebar_slots(width, toggle), 3);

        let first = metrics::SIDEBAR_PITCH.mul_add(-2., width - metrics::HEADER_CENTER);
        let toggle_center = toggle + BUTTON / 2.;
        assert!(first - toggle_center > metrics::SIDEBAR_PITCH);
        assert_eq!(metrics::SIDEBAR_PITCH, 30.);
    }

    #[test]
    fn resizing_the_sidebar_never_overlaps_the_toggle_or_clips_actions() {
        for width in 160_u16..=480 {
            let width = f32::from(width);
            for toggle in [titlebar::AFTER_LIGHTS, metrics::BUTTON_INSET] {
                for restore in [true, false] {
                    let count = sidebar_slots(width, toggle).min(3 + usize::from(restore));
                    let span = f32::from(u8::try_from(count).unwrap()) * metrics::SIDEBAR_PITCH;
                    let first = width - metrics::BUTTON_INSET - span + metrics::SIDEBAR_GAP;

                    assert!(first >= toggle + BUTTON);
                    if count < 3 + usize::from(restore) {
                        assert!(first - metrics::SIDEBAR_PITCH < toggle + BUTTON);
                    }

                    assert_eq!(first.fract(), 0.);
                    assert!((1..=3 + usize::from(restore)).contains(&count));
                }
            }
        }
    }

    #[test]
    fn resizing_keeps_visible_actions_in_the_same_slot_from_the_divider() {
        for side in [SidebarPosition::Left, SidebarPosition::Right] {
            for zoomed in [true, false] {
                let from_divider = |slots| {
                    let mut tools = toolbar_tools(slots, zoomed, Some(side));
                    if side == SidebarPosition::Left {
                        tools.reverse();
                    }

                    tools.into_iter().flatten().collect::<Vec<_>>()
                };

                assert_eq!(from_divider(1), [Tool::Commands { overflow: true }]);
                let full = from_divider(4);
                assert_eq!(full[1], Tool::Commands { overflow: false });
                assert_eq!(full.last(), Some(&Tool::Activity));
                assert_eq!(full.contains(&Tool::Restore), zoomed);

                for count in 2..=full.len() {
                    assert_eq!(from_divider(count), full[..count]);
                }
            }
        }
    }

    #[test]
    fn more_contains_each_hidden_action_once_and_the_command_palette() {
        for side in [SidebarPosition::Left, SidebarPosition::Right] {
            for zoomed in [false, true] {
                for slots in 1..(3 + usize::from(zoomed)) {
                    let shown = toolbar_tools(slots, zoomed, Some(side));
                    let more: Vec<_> = hidden_actions(shown, zoomed).collect();

                    assert_eq!(more.first(), Some(&Tool::Activity));
                    assert_eq!(more.contains(&Tool::Restore), zoomed && slots < 3);
                    assert_eq!(more.contains(&Tool::NewTab), slots < 2);

                    assert_eq!(
                        more.iter()
                            .filter(|tool| matches!(tool, Tool::Commands { .. }))
                            .count(),
                        1
                    );
                    assert_eq!(more.len() + slots - 1, 3 + usize::from(zoomed));
                }
            }
        }
    }

    #[test]
    fn narrow_sidebars_drop_a_whole_slot_instead_of_compressing_icons() {
        let toggle = titlebar::AFTER_LIGHTS;

        for (width, count) in [
            (160., 1),
            (189., 1),
            (190., 2),
            (219., 2),
            (220., 3),
            (239., 3),
            (249., 3),
            (250., 4),
        ] {
            assert_eq!(sidebar_slots(width, toggle), count);
        }

        let minimum = layout::logical_pixels(kade_config::Workspace::MIN_SIDEBAR_WIDTH);
        let group_end = metrics::BUTTON_INSET + BUTTON + metrics::SIDEBAR_PITCH;
        assert!(minimum - group_end >= group_end + metrics::SIDEBAR_GAP);
    }
}
