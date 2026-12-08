use super::WindowLayout;
use crate::layout::{FloatingPane, MAX_FLOATING_PANES, MAX_PANES_PER_WINDOW, floating};
use crate::{BlockId, UndoOrder};
use std::iter;

impl WindowLayout {
    /// Reinsert held panes next to their surviving neighbors in this tab.
    /// Keep the current layout's edits, name and floating groups.
    ///
    /// The returning pane IDs come from the original layout and are absent from this tab.
    /// Return no layout if the pane count or split depth exceeds the limit.
    #[must_use]
    pub fn restore_panes(&self, original: &Self, returning: &[BlockId]) -> Option<Self> {
        if self.blocks.len() + returning.len() > MAX_PANES_PER_WINDOW {
            return None;
        }

        let saved =
            original.visible(|block| self.blocks.contains(block) || returning.contains(block))?;
        let mut restored = self.clone();
        if saved
            .visible(|block| !returning.contains(block))
            .is_some_and(|remaining| {
                self.blocks == remaining.blocks
                    && self.tree.same_placement(&remaining.tree)
                    && self.floating == remaining.floating
            })
        {
            restored.blocks = saved.blocks;
            restored.tree = saved.tree;
            restored.floating = saved.floating;
            return Some(restored);
        }

        let first_returning = u8::try_from(restored.blocks.len()).ok()?;
        restored.blocks.extend(
            saved
                .blocks
                .iter()
                .filter(|block| returning.contains(block)),
        );
        let slot = |blocks: &[BlockId], id: u8| {
            let block = blocks.get(usize::from(id))?;
            let index = restored
                .blocks
                .iter()
                .position(|candidate| candidate == block)?;
            u8::try_from(index).ok()
        };
        let tree = original
            .tree
            .filter_map_panes(|id| Some(slot(&original.blocks, id)))?;
        restored.tree.restore_splits(&tree, first_returning)?;
        let groups: Vec<_> = original
            .floating
            .iter()
            .filter_map(|group| group.filter_map(|id| slot(&original.blocks, id)))
            .collect();
        restore_floating(
            &mut restored.floating,
            &groups,
            first_returning,
            restored.blocks.len(),
        );
        restored
            .tree
            .valid_for(restored.blocks.len())
            .then_some(restored)
    }
}

fn restore_floating(
    current: &mut Vec<FloatingPane>,
    saved: &[FloatingPane],
    first_returning: u8,
    pane_count: usize,
) {
    let mut room = MAX_FLOATING_PANES.min(pane_count - 1) - floating::count(current);
    for (index, group) in saved.iter().enumerate() {
        let Some(returning) = group.filter_map(|id| (id >= first_returning).then_some(id)) else {
            continue;
        };
        let count = 1 + returning.splits.len();
        if count > room {
            continue;
        }
        room -= count;
        let position = |anchor: &FloatingPane| {
            current
                .iter()
                .position(|live| anchor.members().any(|member| live.contains(member)))
        };
        if let Some(index) = position(group) {
            restore_members(&mut current[index], group, &returning);
        } else {
            let index = saved[index + 1..]
                .iter()
                .find_map(position)
                .or_else(|| {
                    saved[..index]
                        .iter()
                        .rev()
                        .find_map(position)
                        .map(|i| i + 1)
                })
                .unwrap_or(0);
            current.insert(index, returning);
        }
    }
}

fn restore_members(current: &mut FloatingPane, saved: &FloatingPane, returning: &FloatingPane) {
    let mut order = UndoOrder::default();
    order.remember(saved.members(), iter::empty());
    let mut members: Vec<_> = current.members().collect();
    for member in returning.members() {
        members.insert(order.index(member, members.iter().copied()), member);
    }
    current.pane = members.remove(0);
    current.splits = members;
}
