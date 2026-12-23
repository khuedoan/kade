pub(crate) mod cache;

use super::{Desktop, pointer, titlebar};
use crate::components::chrome;
use crate::components::chrome::Pressable as _;
#[cfg(feature = "frame-trace")]
use crate::frame_recorder;
use crate::settings::Settings;
use crate::sidebar::{FocusMode, Sidebar};
use crate::{components, layout};
use gpui::prelude::*;
use gpui::{App, Div, MouseButton, Role, ScrollEvent, Window, div, px, rgb, rgba};

impl Desktop {
    pub(crate) fn window_width(w: &Window) -> i32 {
        layout::whole_units(w.viewport_size().width).max(1)
    }

    pub(crate) fn dims(&self, w: &Window, cx: &App) -> (i32, i32) {
        let window_width = Self::window_width(w);
        let width = window_width
            - self.docked_sidebar_width(window_width, cx)
            - self.panel_width(window_width, cx);

        let mut height = f32::from(w.viewport_size().height);
        if self.sidebar.compact_layout(window_width) {
            height -= chrome::COMPACT_TOOLBAR_HEIGHT + chrome::PANE_RAIL_HEIGHT;
        }

        (width, layout::whole_units(height).max(1))
    }

    fn window_content(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let ui = self.settings.ui();
        self.workspace.remember_focus(&self.machines, w, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ui.canvas))
            .text_color(rgb(ui.text))
            .track_focus(&self.focus)
            .on_key_up(cx.listener(Self::key_up))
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
