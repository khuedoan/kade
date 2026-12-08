//! Resolve split bounds and find adjacent panes in one coordinate system.

use super::navigation::{AtEdge, Direction};
use super::{FloatingBounds, SplitAxis, SplitTree};
use std::ops::Range;

/// Initial window width in logical pixels. The host uses it when no viewport is available.
pub const INITIAL_WIDTH: u16 = 1120;
/// Initial window height in logical pixels.
pub const INITIAL_HEIGHT: u16 = 720;

/// Pane rectangle in logical pixels. The right and bottom coordinates are exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneBounds {
    /// Left edge.
    pub left: i32,
    /// Top edge.
    pub top: i32,
    /// Right edge.
    pub right: i32,
    /// Bottom edge.
    pub bottom: i32,
}

impl From<FloatingBounds> for PaneBounds {
    fn from(bounds: FloatingBounds) -> Self {
        let left = i32::from(bounds.x);
        let top = i32::from(bounds.y);
        Self {
            left,
            top,
            right: left + i32::from(bounds.width),
            bottom: top + i32::from(bounds.height),
        }
    }
}

impl PaneBounds {
    /// Place a rectangle of the given size at the workspace origin.
    #[must_use]
    pub const fn new(width: i32, height: i32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    /// Horizontal distance between the two vertical edges.
    #[must_use]
    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    /// Vertical distance between the two horizontal edges.
    #[must_use]
    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }

    const fn split_right_at(self, offset: i32) -> (Self, Self) {
        let edge = self.left + offset;
        (
            Self {
                right: edge,
                ..self
            },
            Self { left: edge, ..self },
        )
    }

    const fn split_down_at(self, offset: i32) -> (Self, Self) {
        let edge = self.top + offset;
        (
            Self {
                bottom: edge,
                ..self
            },
            Self { top: edge, ..self },
        )
    }
}

/// One branch boundary in a split tree. Both children share the same offset during a drag.
#[derive(Clone, Copy)]
pub struct SplitDivider<P> {
    /// Axis along which the children share space.
    pub axis: SplitAxis,
    /// Full extent of both branches before splitting.
    pub bounds: PaneBounds,
    /// Offset from the start of the split.
    pub offset: i32,
    /// First pane in the leading branch.
    pub first: P,
    /// First pane in the trailing branch.
    pub second: P,
    ratio: (u32, u32),
}

impl<P> SplitDivider<P> {
    /// Available width for a horizontal split or height for a vertical split.
    #[must_use]
    pub const fn span(&self) -> i32 {
        match self.axis {
            SplitAxis::Horizontal => self.bounds.width(),
            SplitAxis::Vertical => self.bounds.height(),
        }
    }

    #[must_use]
    fn offset_at(&self, span: i32) -> i32 {
        if span <= 1 {
            return 0;
        }
        let (part, total) = self.ratio;
        let midpoint = span / 2;
        if total == 0 || part > total {
            return midpoint;
        }
        let offset = i64::from(span) * i64::from(part) / i64::from(total);
        i32::try_from(offset).unwrap_or(midpoint).clamp(1, span - 1)
    }

    /// Smallest span that can contain both children at the current ratio.
    #[must_use]
    pub fn minimum_split_span(&self, first: i32, second: i32) -> i32 {
        let mut low = first.saturating_add(second);
        let mut high = self.span();

        while low < high {
            let span = low.midpoint(high);
            let offset = self.offset_at(span);
            if offset < first || span - offset < second {
                low = span + 1;
            } else {
                high = span;
            }
        }

        low
    }
}

/// The divider visitor can adjust the exact edge before either child is laid out.
pub fn visit_layout<P: Copy + Eq>(
    layout: &SplitTree<P>,
    bounds: PaneBounds,
    mut visit_pane: impl FnMut(P, PaneBounds),
    mut visit_divider: impl FnMut(&mut SplitDivider<P>),
) {
    fn visit<P: Copy + Eq>(
        layout: &SplitTree<P>,
        bounds: PaneBounds,
        pane: &mut impl FnMut(P, PaneBounds),
        divider: &mut impl FnMut(&mut SplitDivider<P>),
    ) {
        match layout {
            SplitTree::Pane { pane: id } => pane(*id, bounds),
            SplitTree::Split {
                axis,
                first,
                second,
                ..
            } => {
                let mut split = SplitDivider {
                    axis: *axis,
                    bounds,
                    offset: 0,
                    first: first.first_pane(),
                    second: second.first_pane(),
                    ratio: layout.split_ratio().expect("split has two branches"),
                };
                split.offset = split.offset_at(split.span());
                divider(&mut split);

                let (a, b) = match axis {
                    SplitAxis::Horizontal => bounds.split_right_at(split.offset),
                    SplitAxis::Vertical => bounds.split_down_at(split.offset),
                };
                visit(first, a, pane, divider);
                visit(second, b, pane, divider);
            }
        }
    }

    visit(layout, bounds, &mut visit_pane, &mut visit_divider);
}

struct Projection {
    forward: Range<i64>,
    across: Range<i64>,
}

impl Projection {
    fn new(direction: Direction, pane: PaneBounds) -> Self {
        let x = i64::from(pane.left)..i64::from(pane.right);
        let y = i64::from(pane.top)..i64::from(pane.bottom);
        let (forward, across) = match direction {
            Direction::Left => (-x.end..-x.start, y),
            Direction::Right => (x, y),
            Direction::Up => (-y.end..-y.start, x),
            Direction::Down => (y, x),
        };

        Self { forward, across }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.across.end.min(other.across.end) > self.across.start.max(other.across.start)
    }

    const fn twice_center(&self) -> i64 {
        self.across.start + self.across.end
    }
}

/// Select the nearest pane that overlaps the origin on the cross axis.
/// At a wrapped edge, start at the opposite side. Break ties by center distance, then key.
#[must_use]
pub fn adjacent_pane<T: Ord>(
    origin: PaneBounds,
    panes: impl IntoIterator<Item = (T, PaneBounds)>,
    direction: Direction,
    edge: AtEdge,
) -> Option<T> {
    let source = Projection::new(direction, origin);
    panes
        .into_iter()
        .filter_map(|(id, pane)| {
            if pane == origin {
                return None;
            }
            let target = Projection::new(direction, pane);
            let wraps = target.forward.start < source.forward.end || !source.overlaps(&target);
            if wraps && edge == AtEdge::Stop {
                return None;
            }

            let cross = source.twice_center().abs_diff(target.twice_center());
            Some((wraps, target.forward.start, cross, id))
        })
        .min()
        .map(|(_, _, _, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::SplitRatio;

    #[test]
    fn a_divider_with_an_invalid_ratio_uses_the_available_midpoint() {
        for ratio in [(0, 0), (9, 8), (u32::MAX, 1)] {
            let divider = SplitDivider {
                axis: SplitAxis::Horizontal,
                bounds: PaneBounds::new(11, 7),
                offset: 0,
                first: 0,
                second: 1,
                ratio,
            };
            for span in [0, 1, 2, 11, i32::MAX] {
                assert_eq!(
                    divider.offset_at(span),
                    span / 2,
                    "ratio {ratio:?}, span {span}"
                );
            }
        }
    }

    #[test]
    fn extreme_nested_splits_fit_tiny_viewports() {
        let mut layout = SplitTree::Pane { pane: 0 };
        assert!(layout.split(0, 1, SplitAxis::Horizontal));
        assert!(layout.split(1, 2, SplitAxis::Vertical));
        assert!(layout.resize_divider(0, 1, SplitRatio::from_percent(1).unwrap()));
        assert!(layout.resize_divider(1, 2, SplitRatio::from_percent(99).unwrap()));

        for (span, widths, heights) in [
            (0, [0, 0, 0], [0, 0, 0]),
            (1, [0, 1, 1], [1, 0, 1]),
            (2, [1, 1, 1], [2, 1, 1]),
            (1_000, [10, 990, 990], [1_000, 990, 10]),
        ] {
            let mut panes = Vec::new();
            visit_layout(
                &layout,
                PaneBounds::new(span, span),
                |_, pane| panes.push(pane),
                |_| {},
            );
            assert_eq!(
                panes.iter().map(|pane| pane.width()).collect::<Vec<_>>(),
                widths
            );
            assert_eq!(
                panes.iter().map(|pane| pane.height()).collect::<Vec<_>>(),
                heights
            );
            assert_eq!(panes[0].right, panes[1].left);
            assert_eq!(panes[1].bottom, panes[2].top);
        }
    }
}
