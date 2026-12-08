//! Floating groups in back-to-front order.

use super::{MAX_FLOATING_PANES, SplitTree};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashSet;
use std::hash::Hash;
use std::iter;

/// Placement in layout pixels. Each client clips the rectangle to its workspace.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FloatingBounds {
    /// Distance from the left edge.
    pub x: u16,
    /// Distance from the top edge.
    pub y: u16,
    /// Requested horizontal span, at least one pixel.
    #[serde(rename = "w")]
    pub width: u16,
    /// Requested vertical span, at least one pixel.
    #[serde(rename = "h")]
    pub height: u16,
}

impl FloatingBounds {
    /// Reject empty rectangles before the client applies its local size limits.
    #[must_use]
    pub const fn valid(self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// Panes that share one floating window and keep their positions in the docked tree.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FloatingPane<Id = u8> {
    /// Leading member. The first remaining split replaces it if it closes.
    #[serde(rename = "i")]
    pub pane: Id,
    /// Other members of the same group, in order.
    #[serde(rename = "s", default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<Id>,

    /// Placement to use when this group is visible.
    #[serde(rename = "b")]
    pub bounds: FloatingBounds,
    /// Hide the group without docking it or discarding its placement.
    #[serde(rename = "m", default, skip_serializing_if = "std::ops::Not::not")]
    pub minimized: bool,
}

impl<Id: Copy + Eq> FloatingPane<Id> {
    /// Yield the leading pane and then its splits.
    pub fn members(&self) -> impl Iterator<Item = Id> + '_ {
        iter::once(self.pane).chain(self.splits.iter().copied())
    }

    /// Test membership, including panes inside a minimized group.
    pub fn contains(&self, id: Id) -> bool {
        self.pane == id || self.splits.contains(&id)
    }

    /// Keep surviving members in order. Preserve bounds and minimized state on promotion.
    pub fn filter_map<New>(&self, map: impl FnMut(Id) -> Option<New>) -> Option<FloatingPane<New>> {
        let mut members = self.members().filter_map(map);
        Some(FloatingPane {
            pane: members.next()?,
            splits: members.collect(),
            bounds: self.bounds,
            minimized: self.minimized,
        })
    }
}

pub(super) fn group_index<P: Copy + Eq>(groups: &[FloatingPane<P>], pane: P) -> Option<usize> {
    groups.iter().position(|group| group.contains(pane))
}

/// Dock the whole group. All its members kept their slots in the split tree.
pub fn dock<Id: Copy + Eq>(groups: &mut Vec<FloatingPane<Id>>, pane: Id) -> bool {
    let Some(index) = group_index(groups, pane) else {
        return false;
    };

    groups.remove(index);
    true
}

/// Show the group in front. Preserve the order of every other group.
pub fn raise<Id: Copy + Eq>(groups: &mut [FloatingPane<Id>], pane: Id) {
    if let Some(index) = group_index(groups, pane) {
        groups[index].minimized = false;
        groups[index..].rotate_left(1);
    }
}

/// Hide a group without changing its position in the stack.
pub fn minimize<Id: Copy + Eq>(groups: &mut [FloatingPane<Id>], pane: Id) {
    if let Some(index) = group_index(groups, pane) {
        groups[index].minimized = true;
    }
}

/// Hide every group, including groups with several splits.
pub fn minimize_all<Id>(groups: &mut [FloatingPane<Id>]) {
    for group in groups {
        group.minimized = true;
    }
}

/// A late drag after docking must not re-create the group.
pub fn bounds_mut<Id: Copy + Eq>(
    groups: &mut [FloatingPane<Id>],
    pane: Id,
) -> Option<&mut FloatingBounds> {
    let group = groups.iter_mut().find(|group| group.contains(pane))?;
    Some(&mut group.bounds)
}

/// A floating edit was rejected before the groups changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FloatingError {
    /// The pane is missing from the split tree.
    #[error("Pane is no longer in this tab")]
    MissingPane,
    /// Every tab must retain a docked pane.
    #[error("Keep at least one pane docked")]
    LastDocked,
    /// The tab cannot accept more floating panes.
    #[error("Floating pane limit reached")]
    Limit,
    /// The proposed rectangle is outside the workspace.
    #[error("Invalid floating pane bounds")]
    InvalidBounds,
    /// The split target is missing from the split tree.
    #[error("Split anchor is no longer in the layout")]
    MissingAnchor,
}

impl<P: Copy + Eq> SplitTree<P> {
    /// Check whether a docked terminal can join the floating layer.
    ///
    /// # Errors
    /// Reject missing IDs, the last docked pane and groups over the tab limit.
    pub fn check_float(&self, groups: &[FloatingPane<P>], pane: P) -> Result<(), FloatingError> {
        let mut total = 0;
        let mut found = false;
        self.visit_panes(|id| {
            total += 1;
            found |= pane == id;
        });

        if !found {
            return Err(FloatingError::MissingPane);
        }

        let members = count(groups);
        if members + 1 >= total {
            return Err(FloatingError::LastDocked);
        }
        if members >= MAX_FLOATING_PANES {
            return Err(FloatingError::Limit);
        }
        Ok(())
    }

    /// Float an existing terminal. A repeat must not reset the current bounds or order.
    ///
    /// # Errors
    /// Reject invalid bounds, missing members and requests over the tab limits.
    pub fn float(
        &self,
        groups: &mut Vec<FloatingPane<P>>,
        pane: P,
        bounds: FloatingBounds,
    ) -> Result<(), FloatingError> {
        if group_index(groups, pane).is_some() {
            return Ok(());
        }

        if !bounds.valid() {
            return Err(FloatingError::InvalidBounds);
        }
        self.check_float(groups, pane)?;
        groups.push(FloatingPane {
            pane,
            splits: Vec::new(),
            bounds,
            minimized: false,
        });
        Ok(())
    }

    /// Place a new or moved pane after insertion in the split tree.
    /// Explicit bounds start a new group. Otherwise use the anchor's layer.
    ///
    /// # Errors
    /// Reject invalid bounds, missing members and requests over the tab limits.
    pub fn place_split(
        &self,
        groups: &mut Vec<FloatingPane<P>>,
        anchor: P,
        pane: P,
        bounds: Option<FloatingBounds>,
    ) -> Result<(), FloatingError> {
        if groups.is_empty() && bounds.is_none() {
            return Ok(());
        }

        if !self.contains(anchor) {
            return Err(FloatingError::MissingAnchor);
        }
        if let Some(bounds) = bounds {
            return self.float(groups, pane, bounds);
        }

        let from = group_index(groups, pane);
        let to = group_index(groups, anchor);
        if from == to {
            return Ok(());
        }

        if let Some(index) = to {
            if from.is_none() {
                self.check_float(groups, pane)?;
            }
            groups[index].splits.push(pane);
        }

        if let Some(index) = from {
            if let Some(rest) = groups[index].filter_map(|id| (id != pane).then_some(id)) {
                groups[index] = rest;
            } else {
                groups.remove(index);
            }
        }

        Ok(())
    }

    /// Project one layer for display or editing. Use `None` for docked panes and a
    /// group index for floating panes. Collapse branches that have one visible child.
    #[must_use]
    pub fn layer(&self, groups: &[FloatingPane<P>], index: Option<usize>) -> Option<Cow<'_, Self>> {
        let tree = match index {
            Some(index) => {
                let group = groups.get(index)?;
                self.filter_map_panes(|id| group.contains(id).then_some(id))
            }
            None if groups.is_empty() => return Some(Cow::Borrowed(self)),
            None => self.filter_map_panes(|id| group_index(groups, id).is_none().then_some(id)),
        };
        tree.map(Cow::Owned)
    }
}

/// Count all floating terminals, including the members of minimized groups.
pub fn count<Id>(groups: &[FloatingPane<Id>]) -> usize {
    groups.iter().map(|group| 1 + group.splits.len()).sum()
}

/// Check size and membership limits. Each member must exist, occur only once and leave room for
/// a docked pane.
pub fn valid<Id: Copy + Eq + Hash>(
    groups: &[FloatingPane<Id>],
    total: usize,
    contains: impl Fn(Id) -> bool,
) -> bool {
    if groups.is_empty() {
        return true;
    }

    let members = count(groups);
    let mut seen = HashSet::new();
    members < total
        && members <= MAX_FLOATING_PANES
        && groups.iter().all(|group| {
            group.bounds.valid() && group.members().all(|id| contains(id) && seen.insert(id))
        })
}

/// If the last docked pane disappears, dock the top group.
pub fn remap<Id: Copy + Eq, New>(
    groups: &[FloatingPane<Id>],
    total: usize,
    mut map: impl FnMut(Id) -> Option<New>,
) -> Vec<FloatingPane<New>> {
    let mut kept: Vec<_> = groups
        .iter()
        .filter_map(|group| group.filter_map(&mut map))
        .collect();
    if count(&kept) == total {
        kept.pop();
    }
    kept
}

#[cfg(test)]
mod tests;
