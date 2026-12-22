//! Resolve navigation before changing focus or raising a floating layer.

use super::Layout;
use crate::components::navigation;
use crate::components::navigation::PaneBounds;
use crate::cycle::{AtEdge, Cycle};
use kade_client::PaneId;
use kade_config::commands::Direction;
use kade_protocol::api::window::SplitAxis;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Navigation {
    Direction(Direction),
    Cycle(Cycle),
}

impl Layout {
    pub(crate) fn navigation_target(&self, step: Navigation, area: PaneBounds) -> Option<PaneId> {
        let placed = self.panes.as_ref()?;
        match step {
            Navigation::Direction(direction) => {
                let tiles = self.display_tiles(area.width(), area.height());
                let origin = tiles.iter().find(|tile| tile.id == placed.focus)?.bounds();
                let panes = tiles.iter().map(|tile| (tile.id, tile.bounds()));
                navigation::adjacent_pane(origin, panes, direction, AtEdge::Stop)
            }
            Navigation::Cycle(cycle) => {
                placed
                    .tree
                    .step_pane(&placed.floating, placed.focus, cycle, AtEdge::Wrap)
            }
        }
    }

    pub(crate) const fn toggle_zoom(&mut self) {
        if let Some(placed) = &mut self.panes {
            placed.zoom = !placed.zoom;
        }
    }

    pub(crate) const fn prefer_split(&mut self, axis: SplitAxis) {
        self.axis = axis;
    }
}
