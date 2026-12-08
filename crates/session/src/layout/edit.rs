//! Update an existing split tree and its floating groups in one checked operation.

use super::floating::FloatingError;
use super::{
    FloatingBounds, FloatingPane, PanePlacement, SplitPolicy, SplitRatio, SplitTree, TiledLayout,
    floating,
};
use serde::{Deserialize, Serialize};

/// How to adjust the proportions of a hosted split tree.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum SplitResize<T> {
    /// Give adjacent columns equal widths and stacked rows equal heights.
    Balance,
    /// Adjust the nearest visible split around a pane.
    Pane {
        /// Terminal to grow or shrink.
        pane: T,
        /// Signed change in percentage points. A positive value grows this pane.
        amount: i8,
    },
    /// Set an absolute split position by its two anchors.
    Divider {
        /// Pane in the leading child.
        first: T,
        /// Pane in the trailing child.
        second: T,
        /// Share of the leading child, from 0.01 through 0.99.
        ratio: SplitRatio,
    },
}

/// Change one floating group by naming a terminal in it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum FloatingEdit<T> {
    /// Move a docked pane to a new group in front of the others.
    Float {
        /// Terminal ID in the target tab.
        pane: T,
        /// Initial placement before the client clips the group.
        bounds: FloatingBounds,
    },
    /// Return the whole group to its positions in the docked layout.
    Dock {
        /// Terminal ID in the target tab.
        pane: T,
    },
    /// Change position and size in a single revision.
    Bounds {
        /// Any member of the floating group.
        pane: T,
        /// Complete rectangle in workspace pixels.
        bounds: FloatingBounds,
    },
    /// Show the group and bring it to the front.
    Raise {
        /// Terminal ID in the target tab.
        pane: T,
    },
    /// Hide the group until the client raises or docks it.
    Minimize {
        /// Terminal ID in the target tab.
        pane: T,
    },
    /// Hide all groups in this tab.
    MinimizeAll,
}

/// One geometry change. Host and viewer resolve targets against their own snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutEdit<T> {
    /// Change the proportions of an existing split.
    Split(SplitResize<T>),
    /// Change one or more floating groups.
    Float(FloatingEdit<T>),
    /// Move a pane relative to another pane.
    Place {
        /// Pane to move.
        pane: T,
        /// Destination.
        target: T,
        /// Requested location or swap.
        placement: PanePlacement,
    },
}

/// A layout change cannot apply to the current tab.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LayoutError {
    /// The requested divider no longer separates these panes.
    #[error("Split is no longer in this tab")]
    MissingSplit,
    /// The proposed placement would create an invalid layout.
    #[error("Cannot place the pane in this layout")]
    InvalidPlacement,
    /// The floating layer rejected the change.
    #[error(transparent)]
    Floating(#[from] FloatingError),
}

impl<T> LayoutEdit<T> {
    /// Resolve all targets before changing the tree or its floating groups.
    ///
    /// # Errors
    /// Reject stale targets and invalid placements without changing either collection.
    pub fn apply<E: From<LayoutError>>(
        &self,
        tree: &mut TiledLayout,
        groups: &mut Vec<FloatingPane>,
        policy: SplitPolicy,
        index: impl Fn(&T) -> Result<u8, E>,
    ) -> Result<(), E> {
        match self {
            Self::Split(resize) => {
                let changed = match resize {
                    SplitResize::Balance => {
                        tree.balance();
                        true
                    }
                    SplitResize::Pane { pane, amount } => {
                        tree.resize_pane(index(pane)?, *amount, groups).is_some()
                    }
                    SplitResize::Divider {
                        first,
                        second,
                        ratio,
                    } => tree.resize_divider(index(first)?, index(second)?, *ratio),
                };
                if !changed {
                    return Err(LayoutError::MissingSplit.into());
                }
            }
            Self::Place {
                pane,
                target,
                placement,
            } => {
                tree.place_pane(groups, index(pane)?, index(target)?, *placement, policy)
                    .ok_or(LayoutError::InvalidPlacement)?;
            }
            Self::Float(edit) => edit.try_map(index)?.apply(tree, groups)?,
        }
        Ok(())
    }
}

impl<T> FloatingEdit<T> {
    /// Resolve the target without changing the action or its bounds.
    ///
    /// # Errors
    /// Return the lookup error when the pane is unavailable.
    pub fn try_map<U, E>(
        &self,
        lookup: impl FnOnce(&T) -> Result<U, E>,
    ) -> Result<FloatingEdit<U>, E> {
        Ok(match self {
            Self::Float { pane, bounds } => FloatingEdit::Float {
                pane: lookup(pane)?,
                bounds: *bounds,
            },
            Self::Dock { pane } => FloatingEdit::Dock {
                pane: lookup(pane)?,
            },
            Self::Bounds { pane, bounds } => FloatingEdit::Bounds {
                pane: lookup(pane)?,
                bounds: *bounds,
            },
            Self::Raise { pane } => FloatingEdit::Raise {
                pane: lookup(pane)?,
            },
            Self::Minimize { pane } => FloatingEdit::Minimize {
                pane: lookup(pane)?,
            },
            Self::MinimizeAll => FloatingEdit::MinimizeAll,
        })
    }
}

impl<P: Copy + Eq> FloatingEdit<P> {
    /// Apply the action to the layer that contains the resolved pane.
    ///
    /// # Errors
    /// Reject invalid bounds or an invalid new group before editing the layers.
    pub fn apply(
        self,
        tree: &SplitTree<P>,
        groups: &mut Vec<FloatingPane<P>>,
    ) -> Result<(), LayoutError> {
        match self {
            Self::Float { pane, bounds } => {
                tree.float(groups, pane, bounds)
                    .map_err(LayoutError::from)?;
            }
            Self::Dock { pane } => {
                floating::dock(groups, pane);
            }
            Self::Raise { pane } => floating::raise(groups, pane),
            Self::Minimize { pane } => floating::minimize(groups, pane),
            Self::MinimizeAll => floating::minimize_all(groups),
            Self::Bounds { pane, bounds } => {
                if !bounds.valid() {
                    return Err(LayoutError::Floating(FloatingError::InvalidBounds));
                }
                if let Some(saved) = floating::bounds_mut(groups, pane) {
                    *saved = bounds;
                }
            }
        }
        Ok(())
    }
}
