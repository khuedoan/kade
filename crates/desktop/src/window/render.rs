pub(crate) mod cache;

use super::{Desktop, pointer, titlebar};
use crate::actions::Command;
use crate::components::chrome;
use crate::components::chrome::Pressable as _;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
#[cfg(feature = "frame-trace")]
use crate::frame_recorder;
#[cfg(target_os = "macos")]
use crate::platform::macos::{CloseWindow, FullScreen, Minimize, SHORTCUT_CONTEXT, Zoom, handoff};
use crate::settings::Settings;
use crate::sidebar::{FocusMode, Sidebar};
use crate::{components, layout};
use gpui::prelude::*;
use gpui::{App, Div, MouseButton, Role, ScrollEvent, Window, div, px, rgb, rgba};
use kade_config::commands::Builtin;
use kade_protocol::terminal::ControlState;

impl Desktop {
    pub(crate) fn window_width(w: &Window) -> i32 {
        layout::whole_units(w.fully_visible_bounds().size.width).max(1)
    }

    pub(crate) fn dims(&self, w: &Window, cx: &App) -> (i32, i32) {
        let window_width = Self::window_width(w);
        let width = window_width
            - self.docked_sidebar_width(window_width, cx)
            - self.panel_width(window_width, cx);

        let mut height = f32::from(w.fully_visible_bounds().size.height);
        if self.sidebar.compact_layout(window_width) {
            height -= chrome::COMPACT_TOOLBAR_HEIGHT + chrome::PANE_RAIL_HEIGHT;
        }

        if Self::android_keys(w) {
            height -= chrome::PANE_RAIL_HEIGHT;
        }
        (width, layout::whole_units(height).max(1))
    }

    pub(crate) fn android_keys(w: &Window) -> bool {
        cfg!(target_os = "android") && w.insets().ime.bottom > px(0.)
    }

    fn file_dialog(&mut self, cx: &Context<Self>) -> Option<Div> {
        let body = self
            .input
            .insert_prompt(&self.settings, &self.workspace, cx)
            .or_else(|| self.file_view(cx))?;
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba((self.settings.ui().overlay << 8) | 0x99))
                .p(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .child(body),
        )
    }

    fn empty_workspace(&self, in_scope: bool, cx: &Context<Self>) -> Div {
        let ui = self.settings.ui();
        let (label, command) = if cfg!(any(target_os = "ios", target_os = "android"))
            && self.workspace.host().is_this_computer()
        {
            ("Add a machine", Command::Action(Builtin::ConnectToHost))
        } else if in_scope {
            ("New terminal", Command::Action(Builtin::NewTerminal))
        } else {
            ("New tab", Command::Action(Builtin::NewTab))
        };

        div().flex_1().flex().items_center().justify_center().child(
            div()
                .id("empty-workspace-new-terminal")
                .when(chrome::metrics::TOUCH, |button| {
                    button
                        .min_h(px(chrome::metrics::TOUCH_TARGET))
                        .flex()
                        .items_center()
                })
                .rounded_md()
                .text_sm()
                .px_4()
                .py_2()
                .bg(rgb(ui.surface))
                .hover(|style| style.bg(rgb(ui.selection)))
                .cursor_pointer()
                .child(label)
                .on_press(cx.listener(move |app, _, w, cx| app.run(&command, w, cx))),
        )
    }

    fn workspace_content(
        &mut self,
        window_width: i32,
        sidebar_width: i32,
        size: (i32, i32),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let compact = self.sidebar.compact_layout(window_width);
        let docked = sidebar_width > 0;
        let sidebar_on_right = self.settings.sidebar_on_right();
        let in_scope = self.workspace.active_tab_in_scope();
        let single_surface = !self.sidebar.can_dock_sidebar(window_width);

        let order =
            if in_scope && (compact || self.sidebar.focus_mode() == Some(FocusMode::Sidebar)) {
                self.workspace.display_layout().ordered_panes()
            } else {
                Vec::new()
            };

        if compact && self.sidebar.compact_open {
            let toolbar = self.toolbar(Some(window_width), w, cx);
            return self.tab_sidebar(window_width, toolbar, w, cx).h_full();
        }

        if !docked && self.overlay.sidebar_filter_palette().is_some() {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        }

        if compact {
            self.sidebar.edge_controls_visible = false;
        }

        let toolbar = compact.then(|| self.toolbar(None, w, cx));
        let sidebar = if docked {
            let toolbar = self.toolbar(Some(sidebar_width), w, cx);
            Some(self.tab_sidebar(sidebar_width, toolbar, w, cx))
        } else {
            self.sidebar.request_tab_reveal();
            None
        };
        let (left_sidebar, right_sidebar) = if sidebar_on_right {
            (None, sidebar)
        } else {
            (sidebar, None)
        };

        let focus_sidebar = (in_scope && self.sidebar.focus_mode() == Some(FocusMode::Sidebar))
            .then(|| self.pane_sidebar(&order, w, cx));
        if !docked && focus_sidebar.is_none() {
            self.sidebar.request_pane_reveal();
        }

        let rail = (compact && in_scope).then(|| {
            self.workspace
                .compact_pane_rail(&self.settings, &order, window_width, cx)
        });
        self.measure_pane_grid(size, single_surface, w);
        let body = if !in_scope || self.workspace.layout().is_empty() {
            self.grid.pane_clock.cancel();
            self.workspace.hide_terminals(&mut self.input);
            self.empty_workspace(in_scope, cx)
        } else {
            self.pane_grid(w, cx)
        };
        let panel = self.render_panel(window_width, cx);

        let content = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .children(toolbar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .children(left_sidebar)
                    .child(body)
                    .children(panel)
                    .children(right_sidebar),
            )
            .children(rail)
            .when_some(focus_sidebar, |root, sidebar| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .when(sidebar_on_right, Styled::flex_row_reverse)
                        .occlude()
                        .bg(rgba((ui.overlay << 8) | 0x55))
                        .child(sidebar)
                        .child(div().flex_1().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|app, _, w, cx| {
                                app.run(&Command::Action(Builtin::ToggleSidebar), w, cx);
                            }),
                        )),
                )
            })
            .when(self.sidebar.focus_mode().is_some(), |root| {
                root.child(self.focus_controls(cx))
            })
            .when(!single_surface, |root| {
                root.child(self.workspace_sidebar_control(window_width, w, cx))
            })
            .when(docked, |root| {
                root.child(self.sidebar_handle(sidebar_width, window_width, cx))
            });

        self.pane_drag_controls(content, cx)
    }

    pub(super) fn toggle_compact_sidebar(&mut self, w: &Window, cx: &mut Context<Self>) {
        w.dismiss_virtual_keyboard();
        self.overlay
            .dismiss_palette(&mut self.workspace, &mut self.input);
        self.machines.set_activity_sidebar(false, cx);
        self.sidebar.compact_open = !self.sidebar.compact_open;
        self.sidebar.request_tab_reveal();
        cx.notify();
    }

    fn pinch_overview(&mut self, event: &gpui::PinchEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(scale) = self.overlay.finish_pinch(event.phase, event.delta) else {
            return;
        };
        if self.overlay.palette.is_some()
            || self.overlay.close_review.is_some()
            || self.previews.file_dialog_open(&self.input)
            || self.input.drag.pane.is_some()
        {
            return;
        }
        // A quarter change in finger spacing distinguishes a pinch from a two-finger pan.
        if scale <= 0.75 && self.overlay.tab_overview.is_none() && !self.sidebar.compact_open {
            w.dismiss_virtual_keyboard();
            self.run(&Builtin::TabOverview.into(), w, cx);
        } else if scale >= 1.25 && self.overlay.tab_overview.is_some() {
            self.overlay.tab_overview = None;
            cx.notify();
        }
    }

    fn swipe_compact(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.input.drag.pane.is_some()
            || self.overlay.palette.is_some()
            || self.previews.file_dialog_open(&self.input)
        {
            return;
        }
        let Some(next) = self.sidebar.compact_swipe(event) else {
            return;
        };
        let bounds = w.fully_visible_bounds();
        let header = event.position.y < bounds.origin.y + px(chrome::COMPACT_TOOLBAR_HEIGHT);
        let tabs = header || self.workspace.display_layout().ordered_panes().len() <= 1;
        let action = match (tabs, next) {
            (true, true) => Builtin::NextTab,
            (true, false) => Builtin::PreviousTab,
            (false, true) => Builtin::NextPane,
            (false, false) => Builtin::PreviousPane,
        };
        self.run(&action.into(), w, cx);
    }

    fn swipe_sidebar(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.input.drag.pane.is_some()
            || self.overlay.palette.is_some()
            || self.previews.file_dialog_open(&self.input)
        {
            return;
        }

        if self.sidebar.should_toggle(
            event,
            self.settings.config.workspace.sidebar_position,
            cx.background_executor().now(),
        ) {
            self.run(&Command::Action(Builtin::ToggleSidebar), w, cx);
        }
    }

    fn notices(&self, workspace: Div, width: i32, height: i32, cx: &Context<Self>) -> Div {
        let ui = self.settings.ui();
        let control = self
            .workspace
            .focused_pane()
            .and_then(|id| self.workspace.panes()[&id].control);
        let top = if self.sidebar.compact_layout(width) {
            chrome::COMPACT_TOOLBAR_HEIGHT
        } else {
            WINDOW_CONTROLS_HEIGHT
        };

        let transfer = self
            .input
            .keyboard
            .pending_paste
            .as_ref()
            .and_then(|paste| paste.transfer.as_ref());
        let notice = || chrome::dialog(ui, ui.surface).absolute().px_3();

        workspace
            .children(self.feedback.render(ui, width, transfer, cx))
            .children(control.map(|state| {
                notice()
                    .top(px(top + 4.))
                    .right_3()
                    .py_1()
                    .text_xs()
                    .child(match state {
                        ControlState::Waiting => "Waiting for pane control",
                        ControlState::Controlling => "You control this pane",
                        ControlState::Watching => "Watching this pane",
                    })
            }))
            .children(self.input.shortcut_notice(
                &self.settings,
                &self.overlay,
                width,
                height,
                cx.platform_info().os,
            ))
            .children(self.input.keyboard.copy_mode.as_ref().map(|mode| {
                notice()
                    .bottom_3()
                    .left_3()
                    .py_2()
                    .text_sm()
                    .child(mode.status())
            }))
            .children(self.feedback.displayed_undo.clone().map(|undo| {
                notice()
                    .bottom(px(12.))
                    .right(px(12.))
                    .max_w(px(260.))
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .child(
                        div()
                            .id("closed-selection")
                            .truncate()
                            .role(Role::Status)
                            .aria_label(undo.label.clone())
                            .child(undo.label.clone()),
                    )
                    .child(
                        div()
                            .id("undo-close")
                            .debug_selector(|| "undo-close".to_owned())
                            .role(Role::Button)
                            .aria_label("Undo close")
                            .cursor_pointer()
                            .text_color(rgb(ui.accent))
                            .child("Undo")
                            .on_press(cx.listener(move |app, _, w, cx| {
                                app.undo_on_host(&undo, w, cx);
                            })),
                    )
            }))
    }

    fn window_root(&self, cx: &Context<Self>) -> Div {
        let ui = self.settings.ui();
        let root = pointer::mouse_releases(div(), cx)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ui.canvas))
            .text_color(rgb(ui.text))
            .track_focus(&self.focus)
            .when(
                cfg!(any(target_os = "ios", target_os = "android")),
                |root| root.on_pinch(cx.listener(Self::pinch_overview)),
            )
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up));

        #[cfg(target_os = "macos")]
        let root = root
            .when(self.handles_shortcuts(), |root| {
                root.key_context(SHORTCUT_CONTEXT)
            })
            .on_action(cx.listener(Self::menu_command))
            .on_action(|_: &Minimize, w, _| w.minimize_window())
            .on_action(|_: &Zoom, w, _| w.zoom_window())
            .on_action(|_: &FullScreen, w, _| w.toggle_fullscreen())
            .on_action(|_: &CloseWindow, w, _| w.remove_window());

        root
    }

    fn window_content(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let ui = self.settings.ui();
        self.workspace.remember_focus(&self.machines, w, cx);
        #[cfg(target_os = "macos")]
        handoff::advertise(self, w, cx);
        if self
            .input
            .keyboard
            .composition
            .as_ref()
            .is_some_and(|state| !w.is_window_active() || !self.accepts_composition(state.pane))
        {
            self.input.keyboard.composition = None;
        }

        let root = self.window_root(cx);

        if self.overlay.palette.is_some() || self.previews.file_dialog_open(&self.input) {
            self.overlay.tab_overview = None;
        }

        let window_width = Self::window_width(w);
        let compact = self.sidebar.compact_layout(window_width);
        if !compact {
            self.sidebar.compact_open = false;
        }
        if !self.sidebar.can_dock_sidebar(window_width) {
            self.cancel_sidebar_resize();
        }
        let sidebar_width = self.docked_sidebar_width(window_width, cx);

        #[cfg(target_os = "macos")]
        let native_controls = {
            let auto_hide = !w.is_fullscreen()
                && self.overlay.tab_overview.is_none()
                && !compact
                && match self.sidebar.focus_mode() {
                    Some(FocusMode::Terminal) => true,
                    Some(FocusMode::Sidebar) => {
                        self.settings.sidebar_on_right() || !self.workspace.active_tab_in_scope()
                    }
                    None => {
                        (sidebar_width == 0 || self.settings.sidebar_on_right())
                            && !self.sidebar.show_pane_headers(&self.settings)
                    }
                };

            titlebar::native_controls(w, cx, auto_hide, ui)
        };
        #[cfg(not(target_os = "macos"))]
        let native_controls = None::<Div>;

        if self.overlay.tab_overview.is_some() {
            let overview = self
                .render_tab_overview(w, cx)
                .children(self.feedback.render(ui, window_width, None, cx));
            let review = self.render_close_review(w, cx);
            return root
                .child(components::ModalBackground::new(overview, review.is_some()))
                .children(review);
        }

        self.sync_activity(cx);
        self.update_find_status(w, cx);

        let size = self.dims(w, cx);
        let workspace = self
            .workspace_content(window_width, sidebar_width, size, w, cx)
            .children(native_controls)
            .when(
                self.settings.config.workspace.sidebar_swipe && !compact,
                |root| root.on_scroll(cx.listener(Self::swipe_sidebar)),
            )
            .when(compact && !self.sidebar.compact_open, |root| {
                root.on_scroll(cx.listener(Self::swipe_compact))
            })
            .when(
                compact
                    && self.settings.config.workspace.sidebar_swipe
                    && !self.previews.file_dialog_open(&self.input),
                |root| {
                    root.on_back_gesture(cx.listener(
                        |app, event: &gpui::BackGestureEvent, w, cx| {
                            if event.phase == gpui::BackGesturePhase::Committed {
                                if app.overlay.palette.is_some() {
                                    app.overlay
                                        .dismiss_palette(&mut app.workspace, &mut app.input);
                                    cx.notify();
                                } else {
                                    app.toggle_compact_sidebar(w, cx);
                                }
                            }
                        },
                    ))
                },
            )
            .children(self.command_menu(w, cx));

        let workspace = self.notices(workspace, window_width, size.1, cx);
        let dialog = self
            .render_close_review(w, cx)
            .or_else(|| self.file_dialog(cx));

        root.child(components::ModalBackground::new(
            workspace,
            dialog.is_some(),
        ))
        .children(dialog)
    }
}

impl Sidebar {
    pub(crate) const fn compact_layout(&self, width: i32) -> bool {
        self.focus_mode().is_none() && chrome::compact(width)
    }

    pub(crate) const fn can_dock_sidebar(&self, width: i32) -> bool {
        self.focus_mode().is_none() && !chrome::compact(width)
    }
}

impl Settings {
    pub(crate) fn sidebar_on_right(&self) -> bool {
        self.config.workspace.sidebar_position == kade_config::SidebarPosition::Right
    }
}

impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if chrome::metrics::TOUCH {
            // GPUI's text_sm is 0.875 rem. Match labels specified in logical pixels.
            w.set_rem_size(px(chrome::metrics::LABEL / 0.875));
        }
        self.present_queued_feedback(cx);
        self.feedback.displayed_undo = self.undo_notice(cx);
        let root = self
            .window_content(w, cx)
            .children(titlebar::resize_handles(w));

        #[cfg(feature = "frame-trace")]
        let root = frame_recorder::overlay(root, cx);

        root
    }
}
