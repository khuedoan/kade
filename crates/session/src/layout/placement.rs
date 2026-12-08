use super::{
    FloatingPane, LayoutError, SplitDirection, SplitPlacement, SplitPolicy, SplitRatio, SplitTree,
    floating,
};
use serde::{Deserialize, Serialize};
use std::{iter, mem};

/// Where to put an existing pane relative to another pane in its tab.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PanePlacement {
    /// Insert the moving pane as the leading column.
    Left,
    /// Insert the moving pane as the trailing column.
    Right,
    /// Insert the moving pane as the top row.
    Above,
    /// Insert the moving pane as the bottom row.
    Below,
    /// Exchange positions in the same layer without changing split proportions.
    Swap,
}

impl PanePlacement {
    /// Resolve a drop using the same sides as a newly launched pane.
    /// A swap retains its existing split and has no insertion side.
    #[must_use]
    pub const fn split_placement(self) -> Option<SplitPlacement> {
        let direction = match self {
            Self::Left => SplitDirection::Left,
            Self::Right => SplitDirection::Right,
            Self::Above => SplitDirection::Up,
            Self::Below => SplitDirection::Down,
            Self::Swap => return None,
        };

        direction.placement()
    }
}

/// A leaf or the smallest split that contains two distinct leaves.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum SplitAnchor<P> {
    /// Split the space of this pane.
    Pane(P),
    /// Split beside the entire branch, preserving its dividers.
    Group {
        /// The pane that supplies the layer and working directory.
        first: P,
        /// A pane on the other side of the group's divider.
        second: P,
    },
}

impl<P> From<P> for SplitAnchor<P> {
    fn from(pane: P) -> Self {
        Self::Pane(pane)
    }
}

impl<P: Copy> SplitAnchor<P> {
    /// Pane used for layer selection and working directory inheritance.
    #[must_use]
    pub const fn primary(self) -> P {
        match self {
            Self::Pane(pane) | Self::Group { first: pane, .. } => pane,
        }
    }

    /// Live identities that must still belong to the destination.
    pub fn members(self) -> impl Iterator<Item = P> {
        let other = match self {
            Self::Pane(_) => None,
            Self::Group { second, .. } => Some(second),
        };
        iter::once(self.primary()).chain(other)
    }

    /// Resolve every identity before changing the layout.
    pub fn try_map<Q>(self, mut map: impl FnMut(P) -> Option<Q>) -> Option<SplitAnchor<Q>> {
        Some(match self {
            Self::Pane(pane) => SplitAnchor::Pane(map(pane)?),
            Self::Group { first, second } => SplitAnchor::Group {
                first: map(first)?,
                second: map(second)?,
            },
        })
    }
}

impl<P: Copy + Eq> SplitAnchor<P> {
    /// Both ends of a group must be in the same visible layout.
    #[must_use]
    pub fn in_one_layer(self, groups: &[FloatingPane<P>]) -> bool {
        match self {
            Self::Pane(_) => true,
            Self::Group { first, second } => {
                first != second
                    && floating::group_index(groups, first) == floating::group_index(groups, second)
            }
        }
    }

    pub(super) fn identifies(self, tree: &SplitTree<P>) -> bool {
        match (self, tree) {
            (Self::Pane(target), SplitTree::Pane { pane }) => *pane == target,
            (
                Self::Group {
                    first: a,
                    second: b,
                },
                SplitTree::Split { first, second, .. },
            ) => {
                (first.contains(a) && second.contains(b))
                    || (first.contains(b) && second.contains(a))
            }
            _ => false,
        }
    }

    fn side_of(
        self,
        pane: P,
        axis: super::SplitAxis,
        first: &SplitTree<P>,
        second: &SplitTree<P>,
    ) -> Option<SplitPlacement> {
        let leaf = Self::Pane(pane);
        if leaf.identifies(first) && self.identifies(second) {
            Some(SplitPlacement::Before(axis))
        } else if self.identifies(first) && leaf.identifies(second) {
            Some(SplitPlacement::After(axis))
        } else {
            None
        }
    }

    /// Return the branch whose space the new pane will share.
    #[must_use]
    pub fn branch(self, tree: &SplitTree<P>) -> Option<&SplitTree<P>> {
        if self.identifies(tree) {
            return Some(tree);
        }
        match tree {
            SplitTree::Pane { .. } => None,
            SplitTree::Split { first, second, .. } => {
                self.branch(first).or_else(|| self.branch(second))
            }
        }
    }
}

/// Place a pane from this tree or another tree beside an existing anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneMove<P> {
    /// Keep this leaf's ID if the pane is already in the tree.
    pub pane: P,
    /// Pane or branch whose space is split.
    pub anchor: SplitAnchor<P>,
    /// Side and axis of the new split.
    pub placement: SplitPlacement,
    /// Share of the left or upper child. Omit to use the split policy.
    pub ratio: Option<SplitRatio>,
}

impl<P: Copy + Eq> PaneMove<P> {
    /// Check whether the move stays docked or within one floating group.
    #[must_use]
    pub fn same_layer(self, groups: &[FloatingPane<P>]) -> bool {
        self.anchor.in_one_layer(groups)
            && floating::group_index(groups, self.pane)
                == floating::group_index(groups, self.anchor.primary())
    }

    /// Check the current layer and divider before accepting a retry.
    #[must_use]
    pub fn matches(self, tree: &SplitTree<P>, groups: &[FloatingPane<P>]) -> bool {
        self.same_layer(groups)
            && tree
                .sibling_split(self.pane, self.anchor)
                .is_some_and(|(side, ratio)| {
                    side == self.placement && self.ratio.is_none_or(|requested| requested == ratio)
                })
    }

    /// Move the leaf and its floating membership in one edit.
    ///
    /// # Errors
    /// Reject an invalid anchor or a layout over its limits.
    /// A failure leaves both the tree and the floating groups unchanged.
    pub fn apply(
        self,
        tree: &mut SplitTree<P>,
        groups: &mut Vec<FloatingPane<P>>,
        policy: SplitPolicy,
    ) -> Result<(), LayoutError> {
        let Self { pane, anchor, .. } = self;
        if !anchor.in_one_layer(groups) || anchor.members().any(|target| target == pane) {
            return Err(LayoutError::InvalidPlacement);
        }
        if self.same_layer(groups) && self.adjust_siblings(tree) {
            return Ok(());
        }

        let mut next = tree
            .filter_map_panes(|id| (id != pane).then_some(id))
            .ok_or(LayoutError::InvalidPlacement)?;
        if !next.insert(self, policy)
            || !next.valid_within(SplitTree::<P>::MAX_LEVELS, &mut |_| true)
        {
            return Err(LayoutError::InvalidPlacement);
        }
        next.place_split(groups, anchor.primary(), pane, None)?;
        *tree = next;
        Ok(())
    }

    fn adjust_siblings(self, tree: &mut SplitTree<P>) -> bool {
        let SplitTree::Split {
            axis,
            ratio,
            equal,
            first,
            second,
            ..
        } = tree
        else {
            return false;
        };
        let Some(side) = self.anchor.side_of(self.pane, *axis, first, second) else {
            return self.adjust_siblings(first) || self.adjust_siblings(second);
        };
        if side.axis() != self.placement.axis() {
            return false;
        }
        let Some(value) = self.ratio else {
            return side == self.placement;
        };
        if side != self.placement {
            mem::swap(first, second);
        }
        *equal = false;
        *ratio = value;
        true
    }
}

impl<P: Copy + Eq> SplitTree<P> {
    fn sibling_split(
        &self,
        pane: P,
        target: SplitAnchor<P>,
    ) -> Option<(SplitPlacement, SplitRatio)> {
        let Self::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };

        if let Some(side) = target.side_of(pane, *axis, first, second) {
            return Some((side, *ratio));
        }

        first
            .sibling_split(pane, target)
            .or_else(|| second.sibling_split(pane, target))
    }

    /// Compare siblings as they appear in the destination layer. Dropping on the current
    /// side changes nothing. Reversing the two visible children keeps their divider.
    pub fn pane_placement(
        &self,
        groups: &[FloatingPane<P>],
        pane: P,
        target: P,
        placement: PanePlacement,
    ) -> Option<PanePlacement> {
        if pane == target || !self.contains(pane) || !self.contains(target) {
            return None;
        }

        let from = floating::group_index(groups, pane);
        let to = floating::group_index(groups, target);
        if from.into_iter().chain(to).any(|i| groups[i].minimized) {
            return None;
        }
        let Some(requested) = placement.split_placement() else {
            return (from == to).then_some(placement);
        };

        if from == to
            && let Some((side, _)) = self
                .layer(groups, from)?
                .sibling_split(pane, SplitAnchor::Pane(target))
        {
            if requested == side {
                return None;
            }
            if requested.axis() == side.axis() {
                return Some(PanePlacement::Swap);
            }
        }

        if from.is_none() && to.is_some() {
            self.check_float(groups, pane).ok()?;
        }

        Some(placement)
    }

    /// Move the leaf and its floating membership together. Return the applied action.
    /// Reversing siblings returns a swap so callers can retain the divider position.
    /// A rejected move leaves both the tree and floating groups unchanged.
    pub fn place_pane(
        &mut self,
        groups: &mut Vec<FloatingPane<P>>,
        pane: P,
        target: P,
        placement: PanePlacement,
        policy: SplitPolicy,
    ) -> Option<PanePlacement> {
        let placement = self.pane_placement(groups, pane, target, placement)?;
        let Some(side) = placement.split_placement() else {
            self.swap_panes(pane, target);
            return Some(placement);
        };

        PaneMove {
            pane,
            anchor: SplitAnchor::Pane(target),
            placement: side,
            ratio: None,
        }
        .apply(self, groups, policy)
        .ok()?;
        Some(placement)
    }
}

#[cfg(test)]
mod tests;
