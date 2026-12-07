use super::{DividerId, SplitAxis, SplitPlacement, SplitTree, TiledLayout};
use crate::layout::SplitRatio;
use std::mem;

#[derive(Clone, Copy)]
enum Side {
    First,
    Second,
}

#[derive(Clone, Copy)]
enum Anchor<'a> {
    Pane(u8),
    Divider(&'a DividerId),
}

impl TiledLayout {
    pub(crate) fn restore_splits(
        &mut self,
        saved: &SplitTree<Option<u8>>,
        first_returning: u8,
    ) -> Option<()> {
        let mut projected = self.project_for_undo(saved)?;
        let mut has_neighbor = false;
        projected.visit_panes(|pane| has_neighbor |= pane < first_returning);
        if has_neighbor {
            self.restore_branches(&projected, first_returning, &projected);
        } else {
            projected.renew_live_dividers(self);
            let (placement, ratio) = saved.fallback_split().unwrap_or((
                SplitPlacement::After(SplitAxis::Horizontal),
                SplitRatio::HALF,
            ));
            let slot = self.first_pane();
            let current = mem::replace(self, Self::Pane { pane: slot });
            let (first, second) = match placement {
                SplitPlacement::Before(_) => (projected, current),
                SplitPlacement::After(_) => (current, projected),
            };
            *self = Self::join(placement.axis(), ratio, false, first, second);
        }
        Some(())
    }

    fn project_for_undo(&self, saved: &SplitTree<Option<u8>>) -> Option<Self> {
        let SplitTree::Split {
            id,
            axis,
            ratio,
            equal,
            first,
            second,
        } = saved
        else {
            return Some(Self::Pane {
                pane: saved.first_pane()?,
            });
        };
        let first = self
            .project_for_undo(first)
            .or_else(|| self.replacement_pane(id, Side::First));
        let second = self
            .project_for_undo(second)
            .or_else(|| self.replacement_pane(id, Side::Second));

        match (first, second) {
            (Some(first), Some(second)) => Some(Self::Split {
                id: id.clone(),
                axis: *axis,
                ratio: if *equal {
                    Self::equal_ratio(*axis, &first, &second)
                } else {
                    *ratio
                },
                equal: *equal,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (first, second) => first.or(second),
        }
    }

    fn replacement_pane(&self, id: &DividerId, side: Side) -> Option<Self> {
        let divider = self.find_branch(Anchor::Divider(id), &mut Vec::new())?;
        let pane = divider.child(side)?.first_pane();
        Some(Self::Pane { pane })
    }

    fn restore_branches(&mut self, saved: &Self, first_returning: u8, original: &Self) -> bool {
        let Self::Split {
            id,
            axis,
            ratio,
            equal,
            first,
            second,
        } = saved
        else {
            return saved.first_pane() < first_returning;
        };
        let (neighbor, returning, before) = match (
            self.restore_branches(first, first_returning, original),
            self.restore_branches(second, first_returning, original),
        ) {
            (true, true) => return true,
            (false, false) => return false,
            (false, true) => (second, first, true),
            (true, false) => (first, second, false),
        };
        let path = self.graft_path(neighbor, original);
        let restored_id = self.restore_divider(id);
        let mut returning = returning.clone();
        returning.renew_live_dividers(self);
        self.graft(&path, |current| {
            let (first, second) = if before {
                (returning, Box::new(current))
            } else {
                (Box::new(current), returning)
            };
            Self::Split {
                id: restored_id,
                axis: *axis,
                ratio: *ratio,
                equal: *equal && Self::equal_ratio(*axis, &first, &second) == *ratio,
                first,
                second,
            }
        });
        true
    }

    fn restore_divider(&self, saved: &DividerId) -> DividerId {
        if self
            .find_branch(Anchor::Divider(saved), &mut Vec::new())
            .is_some()
        {
            DividerId::default()
        } else {
            saved.clone()
        }
    }

    fn renew_live_dividers(&mut self, live: &Self) {
        if let Self::Split {
            id, first, second, ..
        } = self
        {
            *id = live.restore_divider(id);
            first.renew_live_dividers(live);
            second.renew_live_dividers(live);
        }
    }

    fn contains_all(&self, group: &Self) -> bool {
        match group {
            Self::Pane { pane } => self.contains(*pane),
            Self::Split { first, second, .. } => {
                self.contains_all(first) && self.contains_all(second)
            }
        }
    }

    const fn anchor(&self) -> Anchor<'_> {
        match self {
            Self::Pane { pane } => Anchor::Pane(*pane),
            Self::Split { id, .. } => Anchor::Divider(id),
        }
    }

    fn find_branch(&self, anchor: Anchor<'_>, path: &mut Vec<Side>) -> Option<&Self> {
        match (self, anchor) {
            (Self::Pane { pane }, Anchor::Pane(saved)) if *pane == saved => Some(self),
            (Self::Split { id, .. }, Anchor::Divider(saved)) if id.matches(saved) => Some(self),
            (Self::Split { first, second, .. }, _) => {
                for (side, branch) in [(Side::First, first), (Side::Second, second)] {
                    path.push(side);
                    if let Some(found) = branch.find_branch(anchor, path) {
                        return Some(found);
                    }
                    path.pop();
                }
                None
            }
            _ => None,
        }
    }

    fn child(&self, side: Side) -> Option<&Self> {
        let Self::Split { first, second, .. } = self else {
            return None;
        };

        Some(match side {
            Side::First => first,
            Side::Second => second,
        })
    }

    fn surviving_region<'a>(
        &'a self,
        neighbor: &Self,
        saved: &Self,
        path: &mut Vec<Side>,
    ) -> &'a Self {
        let mut saved_path = Vec::new();
        saved.find_branch(neighbor.anchor(), &mut saved_path);
        let mut ancestor = saved;
        let mut region = self;
        let mut candidate = Vec::new();
        for side in saved_path {
            if let Some(branch) = self
                .find_branch(ancestor.anchor(), &mut candidate)
                .and_then(|node| node.child(side))
            {
                let mut has_neighbor = false;
                neighbor.visit_panes(|pane| has_neighbor |= branch.contains(pane));
                if has_neighbor {
                    candidate.push(side);
                    path.clone_from(&candidate);
                    region = branch;
                }
            }
            candidate.clear();
            let Some(child) = ancestor.child(side) else {
                break;
            };
            ancestor = child;
        }

        region
    }

    fn graft_path(&self, neighbor: &Self, saved: &Self) -> Vec<Side> {
        let mut path = Vec::new();
        if self.find_branch(neighbor.anchor(), &mut path).is_some() {
            return path;
        }

        let mut region = self.surviving_region(neighbor, saved, &mut path);
        if let Some(group) = neighbor.filter_map_panes(|pane| region.contains(pane).then_some(pane))
        {
            while let Self::Split { first, second, .. } = region {
                if first.contains_all(&group) {
                    path.push(Side::First);
                    region = first;
                } else if second.contains_all(&group) {
                    path.push(Side::Second);
                    region = second;
                } else {
                    break;
                }
            }
        }
        path
    }

    fn graft(&mut self, path: &[Side], wrap: impl FnOnce(Self) -> Self) {
        if let (
            [side, rest @ ..],
            Self::Split {
                axis,
                ratio,
                equal,
                first,
                second,
                ..
            },
        ) = (path, &mut *self)
        {
            let branch = match side {
                Side::First => &mut *first,
                Side::Second => &mut *second,
            };
            branch.graft(rest, wrap);
            *equal = *equal && Self::equal_ratio(*axis, first, second) == *ratio;
        } else {
            debug_assert!(
                path.is_empty(),
                "a resolved graft path must end at its anchor"
            );
            let placeholder = Self::Pane {
                pane: self.first_pane(),
            };
            *self = wrap(mem::replace(self, placeholder));
        }
    }
}

impl SplitTree<Option<u8>> {
    fn fallback_split(&self) -> Option<(SplitPlacement, SplitRatio)> {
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
        let has_panes = |tree: &Self| {
            let mut present = false;
            tree.visit_panes(|pane| present |= pane.is_some());
            present
        };
        let (branch, placement) = match (has_panes(first), has_panes(second)) {
            (true, false) => (first, SplitPlacement::Before(*axis)),
            (false, true) => (second, SplitPlacement::After(*axis)),
            _ => return None,
        };
        branch.fallback_split().or(Some((placement, *ratio)))
    }
}
