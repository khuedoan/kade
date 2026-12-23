use crate::blocks::terminal::Emulator;
use crate::components::navigation::PaneBounds;
use crate::layout::{Layer, Layout, Tile};
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use crate::workspace::grid::Grid;
use gpui::Window;
use kade_client::PaneId;
use std::time::{Duration, Instant};

pub(crate) struct LayoutFrame {
    original: Vec<Tile>,
    target: Vec<Tile>,
    reversed: bool,
    pub(super) deadline: Instant,
}

fn tiles(layers: &[Layer]) -> impl Iterator<Item = &Tile> {
    layers.iter().flat_map(|layer| &layer.tiles)
}

pub(super) fn settled_layers(layout: &Layout, workspace: PaneBounds) -> Vec<Layer> {
    if layout.single_pane(workspace.width()) {
        layout
            .focused()
            .map(|id| Layer::single(id, workspace))
            .into_iter()
            .collect()
    } else {
        layout.layers(workspace, None, None)
    }
}

impl LayoutFrame {
    fn start(layout: &Layout, workspace: PaneBounds, now: Instant) -> Self {
        Self {
            original: tiles(&settled_layers(layout, workspace)).copied().collect(),
            target: Vec::new(),
            reversed: false,
            deadline: now + Duration::from_millis(20),
        }
    }

    fn retarget(&mut self, layers: &[Layer]) {
        self.reversed = !self.target.is_empty() && tiles(layers).eq(&self.original);

        self.target.clear();
        self.target.extend(tiles(layers).copied());
    }

    fn waiting(
        &self,
        layers: &[Layer],
        now: Instant,
        mut pending: impl FnMut(PaneId) -> bool,
    ) -> bool {
        now < self.deadline
            && tiles(layers).eq(&self.target)
            && (self.reversed || self.target.iter().any(|tile| pending(tile.id)))
    }
}

impl Desktop {
    pub(crate) fn rearrange_panes(&mut self, w: &Window, edit: impl FnOnce(&mut Self)) {
        let (width, height) = self.grid.pane_viewport.size;
        if self.input.drag.pane.is_some()
            || !self.sidebar.can_dock_sidebar(Self::window_width(w))
            || width <= 0
            || height <= 0
        {
            self.cancel_pane_drag();
            edit(self);
            return;
        }

        let workspace = PaneBounds::new(width, height);
        let mut frame = self.grid.layout_frame.take().unwrap_or_else(|| {
            LayoutFrame::start(
                &self.workspace.display_layout(),
                workspace,
                self.grid.pane_clock.now(),
            )
        });
        edit(self);
        let layers = settled_layers(&self.workspace.display_layout(), workspace);
        self.fit_layers(workspace, &layers);
        for tile in &frame.original {
            if let Some(pane) = self.workspace.panes.get(&tile.id) {
                pane.terminal_bounds.set(None);
            }
        }
        frame.retarget(&layers);
        self.grid.layout_frame = Some(frame);
    }
}

impl Grid {
    pub(super) fn update_resize_hold(&mut self, workspace: &mut WorkspaceView, layers: &[Layer]) {
        let Some(pending) = &self.layout_frame else {
            return;
        };

        if !pending.waiting(layers, self.pane_clock.now(), |id| {
            workspace
                .panes
                .get_mut(&id)
                .and_then(|pane| pane.screen_mut())
                .is_some_and(Emulator::waiting_for_resize)
        }) {
            self.layout_frame = None;
        }
    }
}
