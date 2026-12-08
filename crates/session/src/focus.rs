//! Each session has one active window. Each window has one visible focus.
use crate::BlockId;
use crate::layout::FloatingPane;
use serde::{Deserialize, Serialize};

/// Shared selection within a window. Terminal control belongs to the attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct WindowFocus {
    /// This is the active window in its session.
    pub is_active: bool,
    /// A placed block outside minimized layers.
    pub focused_block_id: BlockId,
    /// The selected block when zoom is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoomed_block_id: Option<BlockId>,
}

impl WindowFocus {
    /// Start a new window with a single visible block.
    #[must_use]
    pub const fn new(block: BlockId) -> Self {
        Self {
            is_active: false,
            focused_block_id: block,
            zoomed_block_id: None,
        }
    }

    /// Return the selected block if visible or the first visible block.
    #[must_use]
    pub fn visible(self, blocks: &[BlockId], layers: &[FloatingPane]) -> Option<BlockId> {
        self.reconciled(blocks, layers, &[])
            .map(|focus| focus.focused_block_id)
    }

    /// Keep the selection, then use the caller's visible candidates in order.
    #[must_use]
    pub fn reconciled<'a>(
        mut self,
        blocks: &'a [BlockId],
        layers: &[FloatingPane],
        candidates: impl IntoIterator<Item = &'a BlockId>,
    ) -> Option<Self> {
        let visible = |id: &BlockId| {
            let Some(index) = blocks
                .iter()
                .position(|block| block == id)
                .and_then(|index| u8::try_from(index).ok())
            else {
                return false;
            };
            !layers
                .iter()
                .any(|group| group.minimized && group.contains(index))
        };
        if !visible(&self.focused_block_id) {
            self.focused_block_id = candidates
                .into_iter()
                .chain(blocks)
                .copied()
                .find(visible)?;
        }
        if self.zoomed_block_id != Some(self.focused_block_id) {
            self.zoomed_block_id = None;
        }
        Some(self)
    }
}
