use crate::components::navigation::PaneBounds;
use crate::layout::{self, Tile};
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{Div, MouseButton, Window, div, px};
use kade_client::PaneId;
use kade_protocol::api::window::{FloatingEdit, LayoutEdit};

impl Desktop {
    pub(crate) fn minimize_floats(&mut self, all: bool, cx: &mut Context<Self>) {
        self.input.cancel_pending_input(&mut self.workspace);
        let index = self.workspace.tabs.active();
        let Some(id) = self.workspace.layout().focused() else {
            return;
        };
        let dock = if self.workspace.layout().is_floating(id) {
            self.workspace.layout().first_docked_pane()
        } else {
            None
        };

        let edit = if all {
            FloatingEdit::MinimizeAll
        } else {
            FloatingEdit::Minimize { pane: id }
        };
        if !self.edit_floating(index, &edit) {
            return;
        }
        self.workspace.save();

        if let Some(dock) = dock {
            self.focus_id(dock, cx);
        }
    }

    fn edit_floating(&mut self, index: usize, edit: &FloatingEdit<PaneId>) -> bool {
        let Some(tab) = self
            .workspace
            .catalog()
            .live_window(self.workspace.tabs[index].id)
        else {
            return false;
        };
        let id = tab.id;
        let Ok(edit) = edit.try_map(|pane| {
            self.workspace
                .blocks
                .terminals
                .get(pane)
                .and_then(|pane| pane.process)
                .ok_or(())
        }) else {
            return false;
        };
        self.edit_layout(id, LayoutEdit::Float(edit))
    }

    pub(crate) fn raise_floating_pane(&mut self, index: usize, pane: PaneId) -> bool {
        let layout = &self.workspace.tabs[index].layout;
        !layout.can_raise_float(pane)
            || self.edit_floating(
                index,
                &FloatingEdit::Raise {
                    pane: layout.group(pane).map_or(pane, |group| group.pane),
                },
            )
    }

    pub(crate) fn can_toggle_floating(&self, w: &Window) -> bool {
        let width = Self::window_width(w);
        self.workspace.can_edit_floating()
            && (self.workspace.layout().focused_is_floating()
                || (self.sidebar.focus_mode().is_none()
                    && !self.sidebar.compact_layout(width)
                    && self.workspace.layout().can_toggle_floating()))
    }

    pub(crate) fn toggle_floating_pane(&mut self, width: i32, height: i32) {
        let Some(toggle) = self.workspace.layout().floating_toggle(width, height) else {
            return;
        };
        if self.edit_floating(self.workspace.tabs.active(), &toggle) {
            if self.workspace.layout().zoomed() {
                self.workspace.layout_mut().toggle_zoom();
                self.publish_selection();
            }
            self.workspace.save();
        }
    }

    pub(super) fn floating_handles(
        id: PaneId,
        bounds: PaneBounds,
        workspace: PaneBounds,
        cx: &Context<Self>,
    ) -> Div {
        // Shift the hit area inward at the window edge. The outer five pixels
        // there can belong to the window manager.
        let left = (bounds.left - 4).max(workspace.left);
        let top = (bounds.top - 4).max(workspace.top);
        let right = (bounds.right + 4).min(workspace.right);
        let bottom = (bounds.bottom + 4).min(workspace.bottom);

        let units = |value| px(layout::logical_pixels(value));
        let handles = titlebar::resize_regions(px(9.), px(16.)).map(|(handle, edge)| {
            handle
                .on_drop(cx.listener(Self::drop_on_pane))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event, w, cx| {
                        app.start_floating_drag(id, Some(edge), event, w, cx);
                    }),
                )
        });

        div()
            .absolute()
            .left(units(left))
            .top(units(top))
            .w(units(right - left))
            .h(units(bottom - top))
            .children(handles)
    }

    pub(super) fn commit_floating_drag(&mut self, start: Tile, tile: Tile) {
        let Some(saved) = self
            .workspace
            .layout()
            .group(tile.id)
            .map(|group| group.bounds)
        else {
            return;
        };

        let bounds = tile.keep_untouched_axes(start, saved).floating_bounds();
        let edit = FloatingEdit::Bounds {
            pane: tile.id,
            bounds,
        };
        if self.edit_floating(self.workspace.tabs.active(), &edit) {
            self.workspace.save();
        }
    }
}

impl WorkspaceView {
    pub(crate) fn can_edit_floating(&self) -> bool {
        let Some(entry) = self.active_editor() else {
            return false;
        };

        self.layout()
            .focused()
            .and_then(|id| self.blocks.terminals.get(&id))
            .and_then(|pane| pane.process)
            .is_some_and(|process| entry.layout.blocks.contains(&process.block))
    }
}
