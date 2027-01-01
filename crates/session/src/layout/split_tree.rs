mod restore;

use super::{PaneMove, SplitAnchor, SplitRatio, floating};
use serde::{Deserialize, Serialize};
use std::mem;
use std::sync::Arc;

/// Direction in which a split divides the available span.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxis {
    /// Place the first child to the left of the second.
    #[serde(rename = "x")]
    Horizontal,
    /// Place the first child above the second.
    #[serde(rename = "y")]
    Vertical,
}

/// A resolved side. Only the caller knows the size of a viewport or PTY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitPlacement {
    /// Insert the new pane on the left or above the anchor.
    Before(SplitAxis),
    /// Insert the new pane on the right or below the anchor.
    After(SplitAxis),
}

impl SplitPlacement {
    pub(super) const fn axis(self) -> SplitAxis {
        match self {
            Self::Before(axis) | Self::After(axis) => axis,
        }
    }
}

impl From<SplitAxis> for SplitPlacement {
    fn from(axis: SplitAxis) -> Self {
        Self::After(axis)
    }
}

/// How an insertion affects other panes along the split axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitPolicy {
    /// Split only the selected pane and keep the other dividers in place.
    AnchorOnly,
    /// Share space equally across automatic splits. Keep manual divider positions.
    AutoBalance,
}

/// Identity of one divider for the life of its layout in this process.
#[derive(Clone, Debug, Default)]
pub struct DividerId(Arc<()>);

impl DividerId {
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Recursive layout. The desktop stores local IDs and the host stores pane indexes.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "k")]
pub enum SplitTree<P> {
    /// One terminal occupies this entire region.
    #[serde(rename = "p")]
    Pane {
        /// The identity of the terminal at this leaf.
        #[serde(rename = "i")]
        pane: P,
    },
    /// Two nonempty regions separated by a movable divider.
    #[serde(rename = "s")]
    Split {
        /// Retained when edits keep this divider. Used by Undo.
        #[serde(skip)]
        #[cfg_attr(feature = "schema", schemars(skip))]
        id: DividerId,
        /// Direction from the first child toward the second.
        #[serde(rename = "d")]
        axis: SplitAxis,
        /// Share of the first child, from 0.01 through 0.99.
        #[serde(rename = "r")]
        ratio: SplitRatio,
        /// Count adjacent panes for exact shares in balanced layouts.
        #[serde(rename = "e", default, skip_serializing_if = "std::ops::Not::not")]
        equal: bool,

        /// Left or upper subtree.
        #[serde(rename = "a")]
        first: Box<Self>,
        /// Right or lower subtree.
        #[serde(rename = "b")]
        second: Box<Self>,
    },
}

/// A tree whose leaves index the ordered pane list in a shared tab.
pub type TiledLayout = SplitTree<u8>;

impl<P: PartialEq> PartialEq for SplitTree<P> {
    fn eq(&self, other: &Self) -> bool {
        self.matches_tree(other, |_, _| true)
    }
}

impl<P: Eq> Eq for SplitTree<P> {}

impl<P: PartialEq> SplitTree<P> {
    pub(crate) fn same_placement(&self, other: &Self) -> bool {
        self.matches_tree(other, DividerId::matches)
    }

    fn matches_tree(
        &self,
        other: &Self,
        same_id: impl Fn(&DividerId, &DividerId) -> bool + Copy,
    ) -> bool {
        match (self, other) {
            (Self::Pane { pane }, Self::Pane { pane: other }) => pane == other,
            (
                Self::Split {
                    id,
                    axis,
                    ratio,
                    equal,
                    first,
                    second,
                },
                Self::Split {
                    id: other_id,
                    axis: other_axis,
                    ratio: other_ratio,
                    equal: other_equal,
                    first: other_first,
                    second: other_second,
                },
            ) => {
                axis == other_axis
                    && ratio == other_ratio
                    && equal == other_equal
                    && same_id(id, other_id)
                    && first.matches_tree(other_first, same_id)
                    && second.matches_tree(other_second, same_id)
            }
            _ => false,
        }
    }
}

impl<P> SplitTree<P> {
    /// Maximum number of levels accepted in a tiled layout.
    pub const MAX_LEVELS: usize = 64;

    /// Join two regions with a new divider.
    pub fn join(
        axis: SplitAxis,
        ratio: SplitRatio,
        equal: bool,
        first: Self,
        second: Self,
    ) -> Self {
        Self::Split {
            id: DividerId::default(),
            axis,
            ratio,
            equal,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn units(&self, along: SplitAxis) -> u32 {
        match self {
            Self::Split {
                axis,
                first,
                second,
                ..
            } if *axis == along => first.units(along) + second.units(along),
            _ => 1,
        }
    }

    fn equal_ratio(axis: SplitAxis, first: &Self, second: &Self) -> SplitRatio {
        let a = first.units(axis);
        let total = a + second.units(axis);
        SplitRatio::balanced(a, total)
    }

    /// Balanced groups use exact pane counts, including for thirds.
    pub fn split_ratio(&self) -> Option<(u32, u32)> {
        let Self::Split {
            axis,
            ratio,
            equal,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };

        if *equal {
            let a = first.units(*axis);
            let total = a + second.units(*axis);
            if SplitRatio::exact_balance(a, total) {
                return Some((a, total));
            }
        }
        Some(ratio.parts())
    }

    /// Give adjacent panes equal shares along each axis and update the stored ratios.
    pub fn balance(&mut self) {
        if let Self::Split {
            axis,
            ratio,
            equal,
            first,
            second,
            ..
        } = self
        {
            *equal = true;
            *ratio = Self::equal_ratio(*axis, first, second);
            first.balance();
            second.balance();
        }
    }
}

impl<P: Copy + Eq> SplitTree<P> {
    /// Exchange the two pane IDs without moving their dividers.
    pub fn swap_panes(&mut self, left: P, right: P) {
        match self {
            Self::Pane { pane } if *pane == left => *pane = right,
            Self::Pane { pane } if *pane == right => *pane = left,
            Self::Pane { .. } => (),
            Self::Split { first, second, .. } => {
                first.swap_panes(left, right);
                second.swap_panes(left, right);
            }
        }
    }

    /// Check whether a leaf holds the target ID.
    pub fn contains(&self, target: P) -> bool {
        match self {
            Self::Pane { pane } => *pane == target,
            Self::Split { first, second, .. } => first.contains(target) || second.contains(target),
        }
    }

    /// Split the anchor in half and keep manual proportions on later insertions.
    pub fn split(&mut self, anchor: P, new_pane: P, axis: SplitAxis) -> bool {
        self.insert_split(
            anchor,
            new_pane,
            SplitPlacement::After(axis),
            SplitPolicy::AnchorOnly,
        )
    }

    /// Insert on the selected side. Return false if the anchor is absent. With
    /// balancing enabled, update equal splits on the path to the anchor.
    pub fn insert_split(
        &mut self,
        anchor: P,
        new_pane: P,
        placement: SplitPlacement,
        policy: SplitPolicy,
    ) -> bool {
        self.insert(
            PaneMove {
                pane: new_pane,
                anchor: SplitAnchor::Pane(anchor),
                placement,
                ratio: None,
            },
            policy,
        )
    }

    /// Insert a pane beside its anchor. Return false if the anchor is absent.
    /// An explicit ratio keeps the other dividers at their current sizes.
    pub fn insert(&mut self, plan: PaneMove<P>, policy: SplitPolicy) -> bool {
        self.insert_subtree(
            plan.anchor,
            &Self::Pane { pane: plan.pane },
            plan.placement,
            plan.ratio,
            policy,
        )
    }

    /// Insert a subtree beside its anchor. Return false if the anchor is absent.
    /// Keep the subtrees and their proportions when splitting beside a group or a layout.
    pub fn insert_subtree(
        &mut self,
        anchor: SplitAnchor<P>,
        added: &Self,
        placement: SplitPlacement,
        ratio: Option<SplitRatio>,
        policy: SplitPolicy,
    ) -> bool {
        let policy = if ratio.is_some()
            || matches!(anchor, SplitAnchor::Group { .. })
            || matches!(added, Self::Split { .. })
        {
            SplitPolicy::AnchorOnly
        } else {
            policy
        };
        self.insert_at_anchor(anchor, added, placement, ratio, policy)
    }

    fn insert_at_anchor(
        &mut self,
        anchor: SplitAnchor<P>,
        added: &Self,
        placement: SplitPlacement,
        share: Option<SplitRatio>,
        policy: SplitPolicy,
    ) -> bool {
        let axis = placement.axis();
        if anchor.identifies(self) {
            let added = added.clone();
            let original = mem::replace(
                self,
                Self::Pane {
                    pane: anchor.primary(),
                },
            );
            let (first, second) = match placement {
                SplitPlacement::Before(_) => (added, original),
                SplitPlacement::After(_) => (original, added),
            };
            *self = Self::join(
                axis,
                share.unwrap_or(SplitRatio::HALF),
                policy == SplitPolicy::AutoBalance,
                first,
                second,
            );
            return true;
        }

        match self {
            Self::Pane { .. } => false,
            Self::Split {
                axis: along,
                ratio,
                equal,
                first,
                second,
                ..
            } => {
                let inserted = first.insert_at_anchor(anchor, added, placement, share, policy)
                    || second.insert_at_anchor(anchor, added, placement, share, policy);
                if inserted && *equal && *along == axis {
                    let next = Self::equal_ratio(axis, first, second);
                    match policy {
                        SplitPolicy::AutoBalance => *ratio = next,
                        SplitPolicy::AnchorOnly => *equal = next == *ratio,
                    }
                }
                inserted
            }
        }
    }

    /// Resize the nearest visible split and return its two anchors and new ratio.
    pub fn resize_pane(
        &mut self,
        target: P,
        amount: i8,
        groups: &[super::FloatingPane<P>],
    ) -> Option<(P, P, SplitRatio)> {
        let tree = self.layer(groups, floating::group_index(groups, target))?;
        let (first, second, ratio) = tree.resized_divider(target, i16::from(amount))?;

        if amount != 0 {
            self.resize_divider(first, second, ratio);
        }
        Some((first, second, ratio))
    }

    fn resized_divider(&self, target: P, amount: i16) -> Option<(P, P, SplitRatio)> {
        let Self::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };

        let (branch, delta) = if first.contains(target) {
            (first, amount)
        } else if second.contains(target) {
            (second, -amount)
        } else {
            return None;
        };

        branch.resized_divider(target, amount).or_else(|| {
            Some((
                first.first_pane(),
                second.first_pane(),
                ratio.adjusted(delta),
            ))
        })
    }

    /// Set the split which separates the two panes, in layout order.
    pub fn resize_divider(&mut self, leading: P, trailing: P, value: SplitRatio) -> bool {
        let Self::Split {
            ratio,
            equal,
            first,
            second,
            ..
        } = self
        else {
            return false;
        };

        if first.contains(leading) && second.contains(trailing) {
            *equal = false;
            *ratio = value;
            true
        } else {
            first.resize_divider(leading, trailing, value)
                || second.resize_divider(leading, trailing, value)
        }
    }

    /// Follow the leading side of every divider to the top-left pane.
    pub fn first_pane(&self) -> P {
        match self {
            Self::Pane { pane } => *pane,
            Self::Split { first, .. } => first.first_pane(),
        }
    }

    /// Visit leaves in layout order, starting with the leading child of each split.
    pub fn visit_panes(&self, mut visit: impl FnMut(P)) {
        self.visit_leaves(&mut visit);
    }

    fn visit_leaves(&self, visit: &mut impl FnMut(P)) {
        match self {
            Self::Pane { pane } => visit(*pane),
            Self::Split { first, second, .. } => {
                first.visit_leaves(visit);
                second.visit_leaves(visit);
            }
        }
    }

    /// Map the leaves, collapse empty branches and recalculate equal shares. Return no tree
    /// when no leaves survive.
    pub fn filter_map_panes<Q>(&self, mut map: impl FnMut(P) -> Option<Q>) -> Option<SplitTree<Q>> {
        self.map_leaves(&mut map)
    }

    fn map_leaves<Q>(&self, map: &mut impl FnMut(P) -> Option<Q>) -> Option<SplitTree<Q>> {
        match self {
            Self::Pane { pane } => map(*pane).map(|pane| SplitTree::Pane { pane }),
            Self::Split {
                id,
                axis,
                ratio,
                equal,
                first,
                second,
            } => match (first.map_leaves(map), second.map_leaves(map)) {
                (Some(first), Some(second)) => Some(SplitTree::Split {
                    id: id.clone(),
                    axis: *axis,
                    equal: *equal,
                    ratio: if *equal {
                        SplitTree::equal_ratio(*axis, &first, &second)
                    } else {
                        *ratio
                    },
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (first, second) => first.or(second),
            },
        }
    }

    /// Check the depth limit and require the predicate to accept each leaf.
    pub fn valid_within(&self, levels: usize, accept: &mut impl FnMut(P) -> bool) -> bool {
        if levels == 0 {
            return false;
        }

        match self {
            Self::Pane { pane } => accept(*pane),
            Self::Split { first, second, .. } => {
                first.valid_within(levels - 1, accept) && second.valid_within(levels - 1, accept)
            }
        }
    }
}

impl SplitTree<u8> {
    /// Require each index in a nonempty tab exactly once and at most 64 tree levels.
    #[must_use]
    pub fn valid_for(&self, pane_count: usize) -> bool {
        if !(1..=super::MAX_PANES_PER_WINDOW).contains(&pane_count) {
            return false;
        }

        let mut slots = [false; super::MAX_PANES_PER_WINDOW];
        let seen = &mut slots[..pane_count];
        self.valid_within(Self::MAX_LEVELS, &mut |pane| {
            seen.get_mut(usize::from(pane))
                .is_some_and(|slot| !mem::replace(slot, true))
        }) && seen.iter().all(|&found| found)
    }
}

impl<P: Copy + Eq> SplitTree<P> {
    /// Restore each extra subtree next to a surviving pane after the shared tree changes.
    /// Return the first surviving pane in the old subtree.
    pub fn merge_splits(&mut self, old: &Self, hosted: &[P]) -> Option<P> {
        let Self::Split {
            first,
            second,
            axis,
            ratio,
            ..
        } = old
        else {
            let id = old.first_pane();
            return hosted.contains(&id).then_some(id);
        };
        let (peer, local, side) = match (
            self.merge_splits(first, hosted),
            self.merge_splits(second, hosted),
        ) {
            (Some(id), None) => (id, second, SplitPlacement::After(*axis)),
            (None, Some(id)) => (id, first, SplitPlacement::Before(*axis)),
            (left, right) => return left.or(right),
        };
        self.insert_subtree(
            SplitAnchor::Pane(peer),
            local,
            side,
            Some(*ratio),
            SplitPolicy::AnchorOnly,
        );
        Some(peer)
    }
}
