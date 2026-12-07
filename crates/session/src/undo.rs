use std::collections::BTreeSet;

/// Relative order of resources still visible or reserved for Undo.
#[derive(Clone)]
pub struct UndoOrder<Id>(Vec<Id>);

impl<Id> Default for UndoOrder<Id> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<Id: Copy + Ord> UndoOrder<Id> {
    /// Save the current order before a close. Retain gaps for earlier closes until they expire.
    pub fn remember(
        &mut self,
        visible: impl Iterator<Item = Id>,
        closed: impl Iterator<Item = Id>,
    ) {
        let mut order: Vec<_> = visible.collect();
        let hidden: BTreeSet<_> = closed.collect();

        for id in &self.0 {
            if hidden.contains(id) && !order.contains(id) {
                order.insert(self.index(*id, order.iter().copied()), *id);
            }
        }

        self.0 = order;
    }

    /// Restore after the nearest surviving predecessor, or before the nearest successor.
    pub fn index(&self, id: Id, visible: impl Iterator<Item = Id> + Clone) -> usize {
        let Some(slot) = self.0.iter().position(|entry| *entry == id) else {
            return visible.count();
        };

        let position = |anchor: &Id| visible.clone().position(|entry| entry == *anchor);
        if let Some(before) = self.0[..slot].iter().rev().find_map(position) {
            return before + 1;
        }

        self.0[slot + 1..].iter().find_map(position).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::UndoOrder;
    use std::iter;

    #[test]
    fn successive_closes_restore_the_original_order_in_either_direction() {
        for restore in [[1, 2], [2, 1]] {
            for first in [1, 2] {
                let mut order = UndoOrder::default();
                order.remember(0..4, iter::empty());
                order.remember((0..4).filter(|id| *id != first), iter::once(first));
                let mut visible = vec![0, 3];
                for id in restore {
                    let index = order.index(id, visible.iter().copied());
                    visible.insert(index, id);
                }
                assert_eq!(visible, [0, 1, 2, 3]);
            }
        }
    }

    #[test]
    fn replacement_blocks_do_not_inherit_expired_positions() {
        let mut order = UndoOrder::default();
        order.remember(0..5, iter::empty());
        order.remember([4, 0, 5].into_iter(), [1, 2].into_iter());
        assert_eq!(order.index(1, [4, 0, 5].into_iter()), 2);
        assert_eq!(order.index(2, [6, 5].into_iter()), 1);
        assert_eq!(order.index(3, [4, 5].into_iter()), 2);
    }
}
