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

#[cfg(test)]
mod tests {
    use super::WindowLayout;
    use crate::BlockId;
    use crate::layout::geometry::{PaneBounds, visit_layout};
    use crate::layout::{PaneMove, SplitAxis, SplitPlacement, SplitPolicy, SplitRatio};
    use serde_json::json;

    fn nested_split_window() -> WindowLayout {
        serde_json::from_value(json!({
            "name": "Work",
            "blocks": (1..=4).map(|id| format!("{id:032x}")).collect::<Vec<_>>(),
            "tree": {
                "k": "s", "d": "y", "r": 0.5,
                "a": {
                    "k": "s", "d": "x", "r": 0.5,
                    "a": {"k": "p", "i": 0},
                    "b": {
                        "k": "s", "d": "y", "r": 0.5,
                        "a": {"k": "p", "i": 1},
                        "b": {"k": "p", "i": 2}
                    }
                },
                "b": {"k": "p", "i": 3}
            }
        }))
        .unwrap()
    }

    fn bounds(window: &WindowLayout, block: BlockId) -> PaneBounds {
        let mut result = None;
        visit_layout(
            &window.tree,
            PaneBounds::new(100, 100),
            |pane, bounds| {
                if window.blocks[usize::from(pane)] == block {
                    result = Some(bounds);
                }
            },
            |_| {},
        );
        result.unwrap()
    }

    #[test]
    fn undo_uses_the_surviving_group_after_an_equal_ratio_move() {
        let saved = nested_split_window();
        let returning = saved.blocks[0];
        let mut current = saved.visible(|block| *block != returning).unwrap();
        PaneMove {
            pane: 2,
            anchor: 0.into(),
            placement: SplitPlacement::Before(SplitAxis::Vertical),
            ratio: Some(SplitRatio::HALF),
        }
        .apply(
            &mut current.tree,
            &mut current.floating,
            SplitPolicy::AnchorOnly,
        )
        .unwrap();

        let restored = current.restore_panes(&saved, &[returning]).unwrap();
        assert_eq!(bounds(&restored, returning), PaneBounds::new(50, 100));
    }

    #[test]
    fn undo_keeps_the_resized_divider_after_a_swap_across_it() {
        let saved = nested_split_window();
        let returning = saved.blocks[0];
        let mut current = saved.visible(|block| *block != returning).unwrap();
        current.blocks.swap(1, 2);
        assert!(
            current
                .tree
                .resize_divider(0, 2, SplitRatio::from_percent(55).unwrap())
        );

        let restored = current.restore_panes(&saved, &[returning]).unwrap();
        assert_eq!(bounds(&restored, returning), PaneBounds::new(50, 55));
        assert_eq!(bounds(&restored, saved.blocks[2]).width(), 100);
    }

    #[test]
    fn undo_keeps_a_new_group_member_after_the_old_member_leaves() {
        let saved = nested_split_window();
        let [returning, _, leaving, _] = saved.blocks.as_slice() else {
            unreachable!();
        };
        let mut current = saved.visible(|block| block != returning).unwrap();
        let added = "00000000000000000000000000000005".parse().unwrap();
        current.blocks.push(added);
        assert!(current.tree.split(1, 3, SplitAxis::Horizontal));
        let current = current.visible(|block| block != leaving).unwrap();

        let restored = current.restore_panes(&saved, &[*returning]).unwrap();
        assert_eq!(bounds(&restored, *returning), PaneBounds::new(50, 50));
        assert_eq!(bounds(&restored, added).left, 50);
    }
}
