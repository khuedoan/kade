//! Track resources by identity, including services and terminals outside the layout.

use kade_protocol::BlockId;
use kade_protocol::api::block::BlockDescriptor;
use std::collections::HashMap;

/// A session's live blocks in catalog order.
#[derive(Default, PartialEq, Eq)]
pub struct BlockTracker {
    order: Vec<BlockId>,
    entries: HashMap<BlockId, BlockDescriptor>,
}

impl BlockTracker {
    pub(crate) fn insert(&mut self, block: BlockDescriptor) {
        self.order.push(block.block);
        self.entries.insert(block.block, block);
    }

    /// Resolve a resource without looking up a terminal handle or window.
    #[must_use]
    pub fn get(&self, id: BlockId) -> Option<&BlockDescriptor> {
        self.entries.get(&id)
    }

    /// All blocks, whether or not a view has opened their content.
    #[must_use]
    pub fn ids(&self) -> &[BlockId] {
        &self.order
    }

    /// First report additions and changes in current order, then removals in old order.
    pub fn changes<'a>(&'a self, previous: &'a Self) -> impl Iterator<Item = BlockId> + 'a {
        self.order
            .iter()
            .filter(|&&id| self.get(id) != previous.get(id))
            .chain(
                previous
                    .order
                    .iter()
                    .filter(|id| !self.entries.contains_key(id)),
            )
            .copied()
    }
}
