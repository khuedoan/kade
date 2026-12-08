//! Select visible panes and windows in layout order or by direction.

use super::geometry::{INITIAL_HEIGHT, INITIAL_WIDTH, PaneBounds, adjacent_pane, visit_layout};
use super::{FloatingPane, SplitTree};
use crate::BlockId;
use crate::window::WindowView;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::iter;

/// A spatial neighbor of the focused pane.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Toward smaller column indices.
    Left,
    /// Toward larger column indices.
    Right,
    /// Toward earlier rows.
    Up,
    /// Toward later rows.
    Down,
}

impl Direction {
    /// Parse a cardinal direction in a configured action.
    #[must_use]
    pub fn parse(argument: &str) -> Option<Self> {
        match argument {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }

    /// Name used in configured actions.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// Step through an ordered list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cycle {
    /// Select the preceding item.
    Previous,
    /// Select the following item.
    Next,
}

/// What happens when a step reaches the end of the layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AtEdge {
    /// Keep the current selection.
    Stop,
    /// Continue from the opposite side.
    Wrap,
}

impl From<bool> for AtEdge {
    fn from(wrap: bool) -> Self {
        if wrap { Self::Wrap } else { Self::Stop }
    }
}

impl Cycle {
    /// Select an adjacent item. Wrapping also starts a list with no current item.
    #[must_use]
    pub fn select<T>(self, items: &[T], current: Option<usize>, edge: AtEdge) -> Option<&T> {
        let (step, start) = match self {
            Self::Previous => (-1, items.last()),
            Self::Next => (1, items.first()),
        };

        current
            .and_then(|index| index.checked_add_signed(step))
            .and_then(|index| items.get(index))
            .or(match edge {
                AtEdge::Stop => None,
                AtEdge::Wrap => start,
            })
    }
}

impl<P: Copy + Eq> SplitTree<P> {
    /// Visit tiled panes, then floating groups from back to front. Skip minimized groups.
    #[must_use]
    pub fn step_pane(
        &self,
        groups: &[FloatingPane<P>],
        focused: P,
        cycle: Cycle,
        edge: AtEdge,
    ) -> Option<P> {
        let layers = iter::once(None).chain(visible_groups(groups).map(|(index, _)| Some(index)));
        let mut panes = Vec::new();
        for layer in layers {
            if let Some(tree) = self.layer(groups, layer) {
                tree.visit_panes(|pane| panes.push(pane));
            }
        }

        let index = panes.iter().position(|&id| id == focused)?;
        let target = *cycle.select(&panes, Some(index), edge)?;
        (target != focused).then_some(target)
    }
}

impl WindowView {
    /// Step through tiled panes, then through visible floating layers from back to front.
    #[must_use]
    pub fn step_block(&self, cycle: Cycle, edge: AtEdge) -> Option<BlockId> {
        let layout = &self.layout;
        let focused = u8::try_from(self.focused_index()?).ok()?;
        let target = layout
            .tree
            .step_pane(&layout.floating, focused, cycle, edge)?;
        layout.blocks.get(usize::from(target)).copied()
    }

    /// Find a spatial neighbor without a client viewport. Prefer the front layer on a tie.
    #[must_use]
    pub fn adjacent_block(&self, direction: Direction, edge: AtEdge) -> Option<BlockId> {
        let layout = &self.layout;
        let mut panes = Vec::with_capacity(layout.blocks.len());
        let mut add_layer = |layer, bounds| {
            if let Some(tree) = layout.tree.layer(&layout.floating, layer) {
                visit_layout(
                    &tree,
                    bounds,
                    |slot, rect| panes.push(((Reverse(layer), slot), rect)),
                    |_| {},
                );
            }
        };

        add_layer(
            None,
            PaneBounds::new(INITIAL_WIDTH.into(), INITIAL_HEIGHT.into()),
        );
        for (i, group) in visible_groups(&layout.floating) {
            add_layer(Some(i), group.bounds.into());
        }

        let current = self.focused_index()?;
        let &(_, origin) = panes
            .iter()
            .find(|((_, slot), _)| usize::from(*slot) == current)?;
        let (_, slot) = adjacent_pane(origin, panes, direction, edge)?;
        layout.blocks.get(usize::from(slot)).copied()
    }
}

fn visible_groups<P>(
    groups: &[FloatingPane<P>],
) -> impl Iterator<Item = (usize, &FloatingPane<P>)> {
    groups
        .iter()
        .enumerate()
        .filter(|(_, group)| !group.minimized)
}
