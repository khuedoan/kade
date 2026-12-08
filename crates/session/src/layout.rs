//! How panes share a tab. Clients and hosts apply the same edits to the same tree.

mod edit;
pub mod floating;
pub mod geometry;
pub mod navigation;
mod placement;
mod ratio;
mod split_tree;

pub use edit::{FloatingEdit, LayoutEdit, LayoutError, SplitResize};
pub use floating::{FloatingBounds, FloatingPane};
pub use placement::{PaneMove, PanePlacement, SplitAnchor};
pub use ratio::{PanePercent, SplitRatio};
pub use split_tree::{DividerId, SplitAxis, SplitPlacement, SplitPolicy, SplitTree, TiledLayout};

use serde::{Deserialize, Serialize};

/// Maximum number of panes in one tab layout.
pub const MAX_PANES_PER_WINDOW: usize = 128;
/// A tab, including its maximum split tree, must fit in one workspace frame.
pub const MAX_FLOATING_PANES: usize = 12;

/// Position of the new pane relative to the anchor.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirection {
    /// Make the new pane the trailing column.
    Right,
    /// Make the new pane the leading column.
    Left,
    /// Make the new pane the top row.
    Up,
    /// Make the new pane the bottom row.
    Down,
    /// Split to the right for a wide terminal and below it otherwise.
    BestFit,
}

impl SplitDirection {
    /// Resolve explicit directions. Best fit needs the caller's actual pane size.
    #[must_use]
    pub const fn placement(self) -> Option<SplitPlacement> {
        match self {
            Self::Left => Some(SplitPlacement::Before(SplitAxis::Horizontal)),
            Self::Right => Some(SplitPlacement::After(SplitAxis::Horizontal)),
            Self::Up => Some(SplitPlacement::Before(SplitAxis::Vertical)),
            Self::Down => Some(SplitPlacement::After(SplitAxis::Vertical)),
            Self::BestFit => None,
        }
    }
}

impl From<SplitAxis> for SplitDirection {
    fn from(axis: SplitAxis) -> Self {
        match axis {
            SplitAxis::Horizontal => Self::Right,
            SplitAxis::Vertical => Self::Down,
        }
    }
}
