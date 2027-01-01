pub use kade_protocol::api::window::geometry::PaneBounds;
pub(crate) use kade_protocol::api::window::geometry::{SplitDivider, adjacent_pane, visit_layout};

/// Gap between panes or between a pane and the workspace edge, in logical pixels.
pub(crate) const WORKSPACE_GUTTER: i32 = 8;

/// Count whole items that fit. An empty or negative space has no slots.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Discard partial slots and saturate negative distances at zero"
)]
pub(crate) fn slots(space: f32, item: f32) -> usize {
    (space / item) as usize
}

/// Inset outer edges by a full gutter. Each pane contributes half the gap at a shared edge.
#[must_use]
pub(crate) fn with_workspace_gutters(tile: PaneBounds, workspace: PaneBounds) -> PaneBounds {
    let inset = |outer_edge| {
        if outer_edge {
            WORKSPACE_GUTTER
        } else {
            WORKSPACE_GUTTER / 2
        }
    };

    PaneBounds {
        left: tile.left + inset(tile.left == workspace.left),
        top: tile.top + inset(tile.top == workspace.top),
        right: tile.right - inset(tile.right == workspace.right),
        bottom: tile.bottom - inset(tile.bottom == workspace.bottom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kade_protocol::api::session::{AtEdge, Direction};
    use kade_protocol::api::window::{SplitAxis, SplitRatio, SplitTree};

    #[test]
    fn extreme_split_spans_preserve_every_pixel() {
        let mut layout = SplitTree::Pane { pane: 0 };
        assert!(layout.split(0, 1, SplitAxis::Horizontal));
        assert!(layout.resize_divider(0, 1, SplitRatio::from_percent(90).unwrap()));

        let area = PaneBounds::new(i32::MAX, 800);
        let mut panes = [area; 2];
        visit_layout(&layout, area, |id, bounds| panes[id] = bounds, |_| {});

        let [first, second] = panes;
        assert_eq!(first.right, 1_932_735_282);
        assert_eq!(first.right, second.left);
        assert_eq!(second.right, area.right);
    }

    #[test]
    fn opposite_edges_of_the_coordinate_range_still_have_a_positive_gap() {
        let left = PaneBounds {
            left: i32::MIN,
            right: i32::MIN + 1,
            ..PaneBounds::new(0, 8)
        };
        let right = PaneBounds {
            left: i32::MAX - 1,
            right: i32::MAX,
            ..left
        };

        let top = PaneBounds {
            top: i32::MIN,
            bottom: i32::MIN + 1,
            ..PaneBounds::new(8, 0)
        };
        let bottom = PaneBounds {
            top: i32::MAX - 1,
            bottom: i32::MAX,
            ..top
        };

        for (origin, target, direction) in [
            (left, right, Direction::Right),
            (right, left, Direction::Left),
            (top, bottom, Direction::Down),
            (bottom, top, Direction::Up),
        ] {
            assert_eq!(
                adjacent_pane(origin, [(9, target)], direction, AtEdge::Stop),
                Some(9)
            );
            assert_eq!(
                adjacent_pane(target, [(9, origin)], direction, AtEdge::Stop),
                None
            );
        }
    }

    #[test]
    fn focus_prefers_distance_then_center_then_id() {
        let origin = PaneBounds::new(8, 8);
        let far = PaneBounds {
            left: 20,
            right: 28,
            ..origin
        };
        let near = PaneBounds {
            left: 8,
            right: 16,
            ..origin
        };
        let offset = PaneBounds {
            top: 5,
            bottom: 13,
            ..near
        };

        assert_eq!(
            adjacent_pane(
                origin,
                [(1, far), (2, offset)],
                Direction::Right,
                AtEdge::Stop
            ),
            Some(2)
        );
        assert_eq!(
            adjacent_pane(
                origin,
                [(1, offset), (2, near)],
                Direction::Right,
                AtEdge::Stop
            ),
            Some(2)
        );
        assert_eq!(
            adjacent_pane(
                origin,
                [(3, near), (2, near)],
                Direction::Right,
                AtEdge::Stop
            ),
            Some(2)
        );
    }

    #[test]
    fn extreme_pane_centers_keep_the_closest_overlapping_neighbor() {
        let area = PaneBounds::new(i32::MAX, 800);
        let top = PaneBounds {
            bottom: 400,
            ..area
        };
        let left = PaneBounds {
            top: 400,
            right: 500,
            ..area
        };
        let right = PaneBounds {
            top: 400,
            left: 500,
            ..area
        };

        assert_eq!(
            adjacent_pane(top, [(1, left), (2, right)], Direction::Down, AtEdge::Stop),
            Some(2)
        );
    }

    #[test]
    fn nested_splits_cover_odd_sized_workspace_without_overlap() {
        let area = PaneBounds {
            left: 12,
            top: 48,
            right: 813,
            bottom: 549,
        };

        let mut tree = SplitTree::Pane { pane: 0 };
        assert!(tree.split(0, 1, SplitAxis::Horizontal));
        assert!(tree.split(1, 2, SplitAxis::Vertical));
        assert!(tree.resize_divider(0, 1, SplitRatio::from_percent(40).unwrap()));
        assert!(tree.resize_divider(1, 2, SplitRatio::from_percent(60).unwrap()));

        let mut panes = [area; 3];
        visit_layout(&tree, area, |id, bounds| panes[id] = bounds, |_| {});
        let [left, top, bottom] = panes;

        assert_eq!(left.width(), 320);
        assert_eq!(top.height(), 300);
        assert_eq!(top.left, left.right);
        assert_eq!(bottom.top, top.bottom);
        assert_eq!(bottom.bottom, area.bottom);
        assert_eq!(left.width() + top.width(), area.width());
        assert_eq!(top.height() + bottom.height(), area.height());

        let left = with_workspace_gutters(left, area);
        let top = with_workspace_gutters(top, area);
        let bottom = with_workspace_gutters(bottom, area);
        assert_eq!(left.left - area.left, 8);
        assert_eq!(top.top - area.top, 8);
        assert_eq!(area.right - top.right, 8);
        assert_eq!(area.bottom - bottom.bottom, 8);
        assert_eq!(top.left - left.right, 8);
        assert_eq!(bottom.top - top.bottom, 8);
    }

    #[test]
    fn focus_requires_an_overlapping_edge() {
        let origin = PaneBounds {
            left: 500,
            top: 300,
            right: 1000,
            bottom: 600,
        };
        let above = PaneBounds {
            left: 500,
            top: 0,
            right: 1000,
            bottom: 292,
        };
        let left = PaneBounds {
            left: 0,
            top: 0,
            right: 492,
            bottom: 600,
        };
        let corner = PaneBounds {
            left: 0,
            top: 600,
            right: 500,
            bottom: 900,
        };

        let panes = [(1, above), (2, left), (3, corner), (4, origin)];
        assert_eq!(
            adjacent_pane(origin, panes, Direction::Up, AtEdge::Stop),
            Some(1)
        );
        assert_eq!(
            adjacent_pane(origin, panes, Direction::Left, AtEdge::Stop),
            Some(2)
        );
        assert_eq!(
            adjacent_pane(origin, panes, Direction::Down, AtEdge::Stop),
            None
        );
    }
}
