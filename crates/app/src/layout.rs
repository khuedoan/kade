mod action;
mod layers;
#[cfg(test)]
mod tests;

pub(crate) use self::action::Navigation;
pub(crate) use self::layers::{Divider, Layer, Tile};
use crate::components;
use crate::components::chrome::COMPACT_WIDTH;
use kade_client::PaneId;
use kade_protocol::api::window::{
    FloatingBounds, FloatingEdit, FloatingPane, MAX_FLOATING_PANES, PanePlacement, SplitAxis,
    SplitPlacement, SplitPolicy, SplitRatio, SplitTree, TiledLayout, WindowLayout, floating,
};
use std::collections::BTreeSet;

/// Convert integer coordinates at the GPUI boundary.
#[expect(
    clippy::cast_precision_loss,
    reason = "GPUI uses f32 for logical pixels, exact for integer distances up to 2^24"
)]
pub(crate) const fn logical_pixels(units: i32) -> f32 {
    units as f32
}

/// Discard a partial layout unit after the caller applies its rounding rule.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Layout uses signed whole units. Saturate distances outside the coordinate range."
)]
pub(crate) fn whole_units(distance: impl Into<f64>) -> i32 {
    distance.into() as i32
}

pub(crate) const MIN_SPLIT_WIDTH: i32 = COMPACT_WIDTH - components::WORKSPACE_SIDEBAR_WIDTH;

#[derive(Clone)]
pub(crate) struct Layout {
    axis: SplitAxis,
    panes: Option<PlacedPanes>,
}

#[derive(Clone)]
struct PlacedPanes {
    tree: SplitTree<PaneId>,
    focus: PaneId,
    zoom: bool,
    floating: Vec<FloatingPane<PaneId>>,
}

pub(crate) struct CheckedLayout<'a>(&'a WindowLayout);

impl<'a> CheckedLayout<'a> {
    pub(crate) fn new(tab: &'a WindowLayout) -> Option<Self> {
        tab.validate().ok()?;
        Some(Self(tab))
    }

    pub(crate) fn apply(
        self,
        layout: &mut Layout,
        panes: &[PaneId],
        local: impl Fn(PaneId) -> bool,
    ) -> bool {
        let tab = self.0;
        assert_eq!(
            tab.blocks.len(),
            panes.len(),
            "Each validated slot needs a local pane"
        );
        let zoomed = layout.zoomed();
        let mut removed = false;
        if let Some(placed) = &layout.panes {
            placed
                .tree
                .visit_panes(|id| removed |= !local(id) && !panes.contains(&id));
        }
        if removed {
            layout.retain(|id| local(id) || panes.contains(&id));
        }
        let changed = layout.apply_split(&tab.tree, panes);
        if changed && zoomed && layout.has_splits() {
            layout.toggle_zoom();
        }
        layout.apply_shared_floating(&tab.floating, panes) || changed || removed
    }
}

impl Layout {
    pub(crate) const fn next_split_axis(&self) -> SplitAxis {
        self.axis
    }

    pub(crate) fn share(&self, panes: &[PaneId]) -> Option<TiledLayout> {
        self.panes
            .as_ref()?
            .tree
            .filter_map_panes(|id| panes.iter().position(|pane| *pane == id)?.try_into().ok())
    }

    pub(crate) fn share_floating(&self, panes: &[PaneId]) -> Vec<FloatingPane> {
        self.panes
            .iter()
            .flat_map(|panes| &panes.floating)
            .filter_map(|group| {
                group.filter_map(|id| panes.iter().position(|pane| *pane == id)?.try_into().ok())
            })
            .collect()
    }

    fn apply_shared_floating(&mut self, floating: &[FloatingPane], panes: &[PaneId]) -> bool {
        let Some(placed) = &mut self.panes else {
            return false;
        };
        let mut groups: Vec<_> = floating
            .iter()
            .filter_map(|group| group.filter_map(|id| panes.get(usize::from(id)).copied()))
            .collect();
        if !groups.is_empty() {
            placed.tree.visit_panes(|id| {
                if !panes.contains(&id)
                    && let Some(peer) =
                        nearest_survivor(&|other| panes.contains(&other), &placed.tree, id, None)
                    && let Some(group) = groups.iter_mut().find(|group| group.contains(peer))
                {
                    group.splits.push(id);
                }
            });
        }
        if placed.floating == groups {
            return false;
        }

        placed.floating = groups;
        placed.ensure_visible_focus();
        true
    }

    #[cfg(test)]
    pub(crate) fn apply_shared(&mut self, layout: &TiledLayout, panes: &[PaneId]) {
        assert!(layout.valid_for(panes.len()));
        self.apply_split(layout, panes);
    }

    fn apply_split(&mut self, shared: &TiledLayout, panes: &[PaneId]) -> bool {
        let Some(mut tree) = shared.filter_map_panes(|slot| panes.get(usize::from(slot)).copied())
        else {
            return false;
        };
        if self
            .panes
            .as_ref()
            .is_some_and(|placed| placed.tree == tree)
        {
            return false;
        }

        if let Some(previous) = &self.panes {
            let hosted = previous
                .tree
                .filter_map_panes(|id| panes.contains(&id).then_some(id));
            if hosted.as_ref() == Some(&tree) {
                return false;
            }
            if hosted.is_none() {
                tree = SplitTree::join(
                    self.axis,
                    SplitRatio::HALF,
                    false,
                    previous.tree.clone(),
                    tree,
                );
            } else {
                tree.merge_splits(&previous.tree, panes);
            }
        }
        let previous = self.panes.take();
        let focus = previous
            .as_ref()
            .map(|placed| placed.focus)
            .filter(|focus| tree.contains(*focus))
            .unwrap_or(panes[0]);
        let floating = previous.map_or_else(Vec::new, |placed| {
            floating::remap(&placed.floating, panes.len(), |id| {
                panes.contains(&id).then_some(id)
            })
        });
        let mut placed = PlacedPanes {
            tree,
            focus,
            zoom: false,
            floating,
        };
        placed.ensure_visible_focus();
        self.panes = Some(placed);
        true
    }

    #[cfg(test)]
    fn validated_panes(&self) -> Option<BTreeSet<PaneId>> {
        let mut ids = BTreeSet::new();
        let Some(placed) = &self.panes else {
            return Some(ids);
        };

        let valid = placed.tree.valid_within(65, &mut |id| ids.insert(id))
            && floating::valid(&placed.floating, ids.len(), |id| ids.contains(&id))
            && ids.contains(&placed.focus)
            && !placed
                .group(placed.focus)
                .is_some_and(|group| group.minimized);
        valid.then_some(ids)
    }

    pub(crate) fn nearest(&self, id: PaneId, matches: impl Fn(PaneId) -> bool) -> Option<PaneId> {
        nearest_survivor(&matches, &self.panes.as_ref()?.tree, id, None)
    }

    pub(crate) fn contains(&self, id: PaneId) -> bool {
        self.panes
            .as_ref()
            .is_some_and(|placed| placed.tree.contains(id))
    }

    pub(crate) fn retain(&mut self, keep: impl Fn(PaneId) -> bool) {
        let Some(mut placed) = self.panes.take() else {
            return;
        };
        let Some(tree) = placed.tree.filter_map_panes(|id| keep(id).then_some(id)) else {
            return;
        };

        if !placed.floating.is_empty() {
            let mut live = BTreeSet::new();
            tree.visit_panes(|id| {
                live.insert(id);
            });
            placed.floating = floating::remap(&placed.floating, live.len(), |id| {
                live.contains(&id).then_some(id)
            });
        }

        if !tree.contains(placed.focus) {
            placed.focus =
                nearest_survivor(&|id| tree.contains(id), &placed.tree, placed.focus, None)
                    .unwrap_or_else(|| tree.first_pane());
        }
        placed.tree = tree;
        placed.ensure_visible_focus();
        self.panes = Some(placed);
    }

    pub(crate) fn first_docked_pane(&self) -> Option<PaneId> {
        self.panes.as_ref()?.first_docked_pane()
    }

    pub(crate) fn last_minimized(&self) -> Option<PaneId> {
        self.panes
            .as_ref()?
            .floating
            .iter()
            .rev()
            .find(|group| group.minimized)
            .map(|group| group.pane)
    }

    #[cfg(test)]
    fn edit_floating(&mut self, edit: FloatingEdit<PaneId>) -> bool {
        let Some(placed) = &mut self.panes else {
            return false;
        };
        if edit.apply(&placed.tree, &mut placed.floating).is_err() {
            return false;
        }
        placed.ensure_visible_focus();
        true
    }

    #[cfg(test)]
    fn balance(&mut self) {
        if let Some(placed) = &mut self.panes {
            placed.tree.balance();
        }
    }

    pub(crate) const fn new() -> Self {
        Self {
            axis: SplitAxis::Horizontal,
            panes: None,
        }
    }

    pub(crate) const fn focused(&self) -> Option<PaneId> {
        match &self.panes {
            Some(placed) => Some(placed.focus),
            None => None,
        }
    }

    pub(crate) fn group(&self, id: PaneId) -> Option<&FloatingPane<PaneId>> {
        self.panes.as_ref()?.group(id)
    }

    pub(crate) fn place_split(&mut self, anchor: PaneId, bounds: Option<FloatingBounds>) -> bool {
        self.panes.as_mut().is_some_and(|placed| {
            placed
                .tree
                .place_split(&mut placed.floating, anchor, placed.focus, bounds)
                .is_ok()
        })
    }

    pub(crate) fn is_floating(&self, id: PaneId) -> bool {
        self.group(id).is_some()
    }

    pub(crate) fn focused_is_floating(&self) -> bool {
        self.focused().is_some_and(|id| self.is_floating(id))
    }

    pub(crate) fn has_floating_panes(&self) -> bool {
        self.panes
            .as_ref()
            .is_some_and(|placed| !placed.floating.is_empty())
    }

    pub(crate) fn has_room_for_float(&self) -> bool {
        self.panes
            .as_ref()
            .is_none_or(|placed| floating::count(&placed.floating) < MAX_FLOATING_PANES)
    }

    pub(crate) fn can_toggle_floating(&self) -> bool {
        self.panes.as_ref().is_some_and(|placed| {
            placed.group(placed.focus).is_some()
                || placed
                    .tree
                    .check_float(&placed.floating, placed.focus)
                    .is_ok()
        })
    }

    pub(crate) fn next_floating_bounds(&self, width: i32, height: i32) -> FloatingBounds {
        let count = self
            .panes
            .as_ref()
            .map_or(0, |placed| placed.floating.len());
        let offset = i32::try_from(count % 5).expect("five floating positions") * 22;
        layers::floating_bounds(
            width / 5 + offset,
            height / 7 + offset,
            width * 3 / 5,
            height * 2 / 3,
        )
    }

    pub(crate) fn floating_toggle(&self, width: i32, height: i32) -> Option<FloatingEdit<PaneId>> {
        let pane = self.focused()?;
        Some(if self.is_floating(pane) {
            FloatingEdit::Dock { pane }
        } else {
            FloatingEdit::Float {
                pane,
                bounds: self.next_floating_bounds(width, height),
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn toggle_floating(&mut self, width: i32, height: i32) -> bool {
        self.floating_toggle(width, height)
            .is_some_and(|edit| self.edit_floating(edit))
    }

    pub(crate) fn can_raise_float(&self, id: PaneId) -> bool {
        self.panes.as_ref().is_some_and(|placed| {
            placed
                .group(id)
                .is_some_and(|group| group.minimized || placed.floating.last() != Some(group))
        })
    }

    pub(crate) fn sync_focus(&mut self, id: PaneId, zoomed: bool) -> bool {
        let Some(placed) = self.panes.as_mut().filter(|placed| placed.visible(id)) else {
            return false;
        };
        let changed = (placed.focus, placed.zoom) != (id, zoomed);
        placed.focus = id;
        placed.zoom = zoomed;
        changed
    }

    pub(crate) fn focus_visible_pane(&mut self, id: PaneId) {
        if let Some(placed) = self.panes.as_mut().filter(|placed| placed.visible(id)) {
            placed.focus = id;
        }
    }

    pub(crate) fn floating_tile(&self, id: PaneId, width: i32, height: i32) -> Option<Tile> {
        Some(Tile::floating(id, self.group(id)?.bounds, width, height))
    }

    #[cfg(test)]
    pub(crate) fn set_floating_bounds(&mut self, pane: PaneId, bounds: FloatingBounds) {
        assert!(self.edit_floating(FloatingEdit::Bounds { pane, bounds }));
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.panes.is_none()
    }

    pub(crate) const fn has_splits(&self) -> bool {
        matches!(
            &self.panes,
            Some(PlacedPanes {
                tree: SplitTree::Split { .. },
                ..
            })
        )
    }

    pub(crate) fn ordered_panes(&self) -> Vec<PaneId> {
        let mut panes = Vec::new();
        if let Some(placed) = &self.panes {
            placed.tree.visit_panes(|id| panes.push(id));
        }

        panes
    }

    pub(crate) fn pane_ids(&self) -> BTreeSet<PaneId> {
        let mut ids = BTreeSet::new();
        if let Some(placed) = &self.panes {
            placed.tree.visit_panes(|id| {
                ids.insert(id);
            });
        }

        ids
    }

    pub(crate) fn preview_host_move(
        &mut self,
        pane: PaneId,
        target: PaneId,
        placement: PanePlacement,
        policy: SplitPolicy,
        hosted: impl Fn(PaneId) -> bool,
    ) -> Option<PanePlacement> {
        let previous = self.panes.as_ref()?.clone();
        self.retain(&hosted);
        let resolved = self.place(pane, target, placement, policy)?;
        let ids = self.ordered_panes();
        let next = self.panes.as_mut()?;
        next.tree.merge_splits(&previous.tree, &ids);
        for group in &mut next.floating {
            if let Some(old) = previous.group(group.pane) {
                group
                    .splits
                    .extend(old.splits.iter().filter(|id| !hosted(**id)));
            }
        }
        Some(resolved)
    }

    pub(crate) fn can_swap(&self, pane: PaneId, target: PaneId) -> bool {
        self.placement(pane, target, PanePlacement::Swap).is_some()
    }

    pub(crate) fn placement(
        &self,
        pane: PaneId,
        target: PaneId,
        placement: PanePlacement,
    ) -> Option<PanePlacement> {
        let placed = self.panes.as_ref()?;
        placed
            .tree
            .pane_placement(&placed.floating, pane, target, placement)
    }

    pub(crate) fn place(
        &mut self,
        pane: PaneId,
        target: PaneId,
        placement: PanePlacement,
        policy: SplitPolicy,
    ) -> Option<PanePlacement> {
        let placed = self.panes.as_mut()?;
        placed
            .tree
            .place_pane(&mut placed.floating, pane, target, placement, policy)
    }

    pub(crate) fn add_pane(&mut self, id: PaneId) {
        self.add_pane_along(id, self.next_split_axis());
    }

    pub(crate) fn add_pane_along(&mut self, id: PaneId, axis: SplitAxis) {
        self.insert_pane(id, axis, SplitPolicy::AnchorOnly);
    }

    pub(crate) fn insert_pane(
        &mut self,
        id: PaneId,
        placement: impl Into<SplitPlacement>,
        policy: SplitPolicy,
    ) {
        match &mut self.panes {
            None => {
                self.panes = Some(PlacedPanes {
                    tree: SplitTree::Pane { pane: id },
                    focus: id,
                    zoom: false,
                    floating: Vec::new(),
                });
            }
            Some(placed) => {
                assert!(
                    placed
                        .tree
                        .insert_split(placed.focus, id, placement.into(), policy),
                    "Cannot split focused pane {} outside the layout",
                    placed.focus
                );
                placed.focus = id;
                placed.zoom = false;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn add(&mut self, ids: &mut kade_client::PaneIds) -> PaneId {
        let id = ids.next().unwrap();
        self.add_pane(id);
        id
    }

    pub(crate) const fn single_pane(&self, width: i32) -> bool {
        self.zoomed() || width < MIN_SPLIT_WIDTH
    }

    pub(crate) const fn zoomed(&self) -> bool {
        matches!(&self.panes, Some(PlacedPanes { zoom: true, .. }))
    }

    #[cfg(test)]
    pub(crate) fn tile(&self, id: PaneId, width: i32, height: i32) -> Option<Tile> {
        if self.single_pane(width) {
            return (self.focused() == Some(id)).then_some(Tile {
                id,
                x: 0,
                y: 0,
                width,
                height,
            });
        }

        self.display_tiles(width, height)
            .into_iter()
            .find(|t| t.id == id)
    }

    #[cfg(test)]
    pub(crate) fn focus_pane(&mut self, id: PaneId) {
        if let Some(placed) = self.panes.as_mut()
            && placed.tree.contains(id)
        {
            placed.focus = id;
            floating::raise(&mut placed.floating, id);
        }
    }
}

impl PlacedPanes {
    fn group(&self, id: PaneId) -> Option<&FloatingPane<PaneId>> {
        self.floating.iter().find(|group| group.contains(id))
    }

    fn visible(&self, id: PaneId) -> bool {
        self.tree.contains(id) && !self.group(id).is_some_and(|group| group.minimized)
    }

    fn first_docked_pane(&self) -> Option<PaneId> {
        let mut docked = None;
        self.tree.visit_panes(|id| {
            if docked.is_none_or(|current| id < current) && self.group(id).is_none() {
                docked = Some(id);
            }
        });
        docked
    }

    fn ensure_visible_focus(&mut self) {
        if self.group(self.focus).is_some_and(|group| group.minimized)
            && let Some(id) = self.first_docked_pane()
        {
            self.focus = id;
            self.zoom = false;
        }
    }
}

fn nearest_survivor(
    live: &impl Fn(PaneId) -> bool,
    previous: &SplitTree<PaneId>,
    focus: PaneId,
    edge: Option<SplitAxis>,
) -> Option<PaneId> {
    match previous {
        SplitTree::Pane { pane } => live(*pane).then_some(*pane),
        SplitTree::Split {
            axis,
            first,
            second,
            ..
        } => {
            if second.contains(focus) || edge == Some(*axis) {
                nearest_survivor(live, second, focus, edge)
                    .or_else(|| nearest_survivor(live, first, focus, Some(*axis)))
            } else {
                nearest_survivor(live, first, focus, edge)
                    .or_else(|| nearest_survivor(live, second, focus, None))
            }
        }
    }
}
