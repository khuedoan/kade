use super::{Surface, joined_edges};
use crate::components::chrome;
use crate::components::navigation::PaneBounds;
use crate::layout::{self, Layout, Tile};
use crate::window::Desktop;
use crate::workspace::movement::DropZones;
use gpui::{App, Bounds, Div, Edges, Pixels, Point, Window, point, px};
use kade_client::PaneId;
use kade_protocol::api::window::{PanePlacement, SplitPolicy};
use std::borrow::Cow;

pub(crate) struct DropTarget {
    pub(crate) pane: PaneId,
    pub(crate) placement: PanePlacement,
    bounds: Bounds<Pixels>,
    joined: Edges<bool>,
}

fn target_style(
    layout: &Layout,
    tile: Tile,
    workspace: PaneBounds,
    compact: bool,
) -> (Surface, Edges<bool>) {
    match layout.floating_tile(tile.id, workspace.width(), workspace.height()) {
        Some(group) => (
            Surface::Floating,
            joined_edges(tile.bounds(), Some(group.bounds())),
        ),
        None if compact => (Surface::Plain, Edges::all(true)),
        None => (Surface::Card, Edges::default()),
    }
}

fn requested_placement(
    bounds: Bounds<Pixels>,
    cursor: Point<Pixels>,
    zones: DropZones,
) -> PanePlacement {
    let offset = cursor - bounds.center();
    let x = offset.x / bounds.size.width;
    let y = offset.y / bounds.size.height;

    if matches!(zones, DropZones::EdgesAndCenter) && x.abs().max(y.abs()) < 0.25 {
        PanePlacement::Swap
    } else if x.abs() >= y.abs() {
        if x < 0. {
            PanePlacement::Left
        } else {
            PanePlacement::Right
        }
    } else if y < 0. {
        PanePlacement::Above
    } else {
        PanePlacement::Below
    }
}

impl DropTarget {
    #[cfg(all(test, feature = "visual-tests", debug_assertions))]
    pub(crate) const fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    pub(crate) const fn label(&self) -> &'static str {
        match self.placement {
            PanePlacement::Swap => "Swap panes",
            PanePlacement::Left => "Move left",
            PanePlacement::Right => "Move right",
            PanePlacement::Above => "Move above",
            PanePlacement::Below => "Move below",
        }
    }

    pub(crate) fn highlight(&self, cursor: Point<Pixels>, color: u32) -> Div {
        let bounds = Bounds::new(self.bounds.origin - cursor, self.bounds.size);
        chrome::pane_drop_highlight(bounds, color, self.joined)
    }
}

impl Desktop {
    /// Use the same hit test for the preview and the final mouse position.
    pub(crate) fn pane_drop_at(&self, source: PaneId, w: &Window, cx: &App) -> Option<DropTarget> {
        let full_width = Self::window_width(w);
        let (width, height) = self.dims(w, cx);
        let display = self.workspace.display_layout();
        let layout = display.as_ref();
        if self.sidebar.compact_layout(full_width)
            || self.sidebar.focus_mode().is_some()
            || layout.single_pane(width)
            || self.overlay.palette.is_some()
            || self.overlay.tab_overview.is_some()
            || self.previews.file_dialog_open(&self.input)
        {
            return None;
        }

        let workspace = PaneBounds::new(width, height);
        let sidebar = if self.settings.sidebar_on_right() {
            0
        } else {
            self.docked_sidebar_width(full_width, cx)
        };

        let cursor = w.mouse_position();
        let x = |p| px(layout::logical_pixels(sidebar + p));
        let y = |p| px(layout::logical_pixels(p));
        let bounds_of = |layout: &Layout, tile: Tile| {
            let (surface, joined) =
                target_style(layout, tile, workspace, self.settings.pane_style.compact);
            let rect = surface.rect(
                tile.bounds(),
                workspace,
                self.sidebar.pane_sidebar_edge(&self.settings),
            );
            let bounds = Bounds::from_corners(
                point(x(rect.left), y(rect.top)),
                point(x(rect.right), y(rect.bottom)),
            );
            (bounds, joined)
        };

        for tile in layout.display_tiles(width, height).into_iter().rev() {
            let (bounds, joined) = bounds_of(layout, tile);
            if !bounds.contains(&cursor) {
                continue;
            }

            let pane = tile.id;
            let zones = self.workspace.drop_zones(source, pane)?;
            let mut target = DropTarget {
                pane,
                placement: requested_placement(bounds, cursor, zones),
                bounds,
                joined,
            };

            let terminals = self.workspace.panes.contains_key(&source)
                && self.workspace.panes.contains_key(&pane);
            let carries_files = terminals && matches!(display, Cow::Owned(_));
            if target.placement != PanePlacement::Swap || carries_files {
                let (mut preview, policy) = if terminals {
                    (
                        self.workspace.layout().clone(),
                        self.workspace.split_policy(&self.settings),
                    )
                } else {
                    (layout.clone(), SplitPolicy::AnchorOnly)
                };
                target.placement = preview.place(source, pane, target.placement, policy)?;
                if carries_files {
                    preview = self.workspace.file_panes.expand_owned(preview);
                }

                let moved = preview
                    .display_tiles(width, height)
                    .into_iter()
                    .find(|tile| tile.id == source)?;
                (target.bounds, target.joined) = bounds_of(&preview, moved);
            }

            return Some(target);
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    use kade_protocol::api::window::SplitPolicy::AutoBalance;

    #[test]
    fn drop_corners_follow_the_destination_layer_after_placement() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        let source = layout.add(&mut pane_ids);
        layout.add(&mut pane_ids);
        let target = layout.add(&mut pane_ids);
        let workspace = PaneBounds::new(1100, 700);
        layout.toggle_floating(workspace.width(), workspace.height());

        let joins = |layout: &Layout, id, compact| {
            let tile = layout
                .tile(id, workspace.width(), workspace.height())
                .unwrap();
            target_style(layout, tile, workspace, compact).1
        };

        assert!(!layout.can_swap(source, target));
        assert_eq!(joins(&layout, source, false), Edges::default());
        assert_eq!(joins(&layout, source, true), Edges::all(true));
        assert_eq!(joins(&layout, target, true), Edges::default());

        let right = Edges {
            right: true,
            ..Edges::default()
        };
        let left = Edges {
            left: true,
            ..Edges::default()
        };
        let bottom = Edges {
            bottom: true,
            ..Edges::default()
        };
        let top = Edges {
            top: true,
            ..Edges::default()
        };

        for (placement, moved, sibling) in [
            (PanePlacement::Left, right, left),
            (PanePlacement::Right, left, right),
            (PanePlacement::Above, bottom, top),
            (PanePlacement::Below, top, bottom),
        ] {
            let mut preview = layout.clone();
            assert_eq!(
                preview.place(source, target, placement, AutoBalance),
                Some(placement)
            );
            assert!(preview.can_swap(source, target));
            assert_eq!(joins(&preview, source, false), moved);
            assert_eq!(joins(&preview, target, false), sibling);

            assert_eq!(
                preview.place(source, target, PanePlacement::Swap, AutoBalance),
                Some(PanePlacement::Swap)
            );
            assert_eq!(joins(&preview, source, true), sibling);
        }
    }

    #[test]
    fn drop_edges_follow_the_target_in_both_orientations() {
        for (width, height) in [(700., 180.), (190., 690.)] {
            let bounds = Bounds::new(point(px(245.), px(120.)), size(px(width), px(height)));
            let at = |x: f32, y: f32| bounds.origin + point(px(width * x), px(height * y));

            for (x, y, side) in [
                (0.05, 0.3, PanePlacement::Left),
                (0.95, 0.7, PanePlacement::Right),
                (0.65, 0.1, PanePlacement::Above),
                (0.45, 0.9, PanePlacement::Below),
                (0.43, 0.59, PanePlacement::Swap),
            ] {
                assert_eq!(
                    requested_placement(bounds, at(x, y), DropZones::EdgesAndCenter),
                    side
                );
            }

            assert_eq!(
                requested_placement(bounds, at(0.5, 0.55), DropZones::Edges),
                PanePlacement::Below
            );
        }
    }
}
