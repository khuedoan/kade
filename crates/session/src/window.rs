//! A window places blocks in a split tree and floating groups.

mod restore;
pub mod selection;

use crate::layout::{FloatingPane, TiledLayout, floating};
use crate::{BlockId, SessionId, WindowFocus, WindowId};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;

/// The same window identity and block references survive moves, retries and Undo.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowView {
    /// Opaque ID reserved while this tab can be restored.
    pub id: WindowId,
    /// Active, focused and zoomed block state from this revision.
    #[serde(flatten)]
    pub focus: WindowFocus,
    /// Pane order, layout, floating groups and display name.
    pub layout: WindowLayout,
    /// Owning session ID. An ungrouped tab has no session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
}

impl WindowView {
    /// Position of the selected block in this layout.
    #[must_use]
    pub fn focused_index(&self) -> Option<usize> {
        self.layout
            .blocks
            .iter()
            .position(|&block| block == self.focus.focused_block_id)
    }
}

/// The ordered pane list is the index space for the split tree and floating groups.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowLayout<T = BlockId> {
    /// A display label that can repeat.
    pub name: String,
    /// Follow the active terminal title until the user sets a name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic_name: bool,

    /// Distinct block references. Layout indexes start at zero.
    pub blocks: Vec<T>,
    /// Docked positions, including the home position of each floating pane.
    pub tree: TiledLayout,
    /// Back-to-front order. Each pane also has a slot in the docked layout.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floating: Vec<FloatingPane>,
}

impl<T> WindowLayout<T> {
    /// Change the reference for each pane without changing its position.
    pub fn map_blocks<U>(self, mut map: impl FnMut(T) -> U) -> WindowLayout<U> {
        let Ok(tab) = self.try_map_blocks(|pane| Ok::<_, Infallible>(map(pane)));
        tab
    }

    /// Resolve each pane in layout order without changing any split or floating index.
    ///
    /// # Errors
    /// Stop at the first unresolvable pane.
    pub fn try_map_blocks<U, E>(
        self,
        resolve: impl FnMut(T) -> Result<U, E>,
    ) -> Result<WindowLayout<U>, E> {
        Ok(WindowLayout {
            name: self.name,
            automatic_name: self.automatic_name,
            blocks: self
                .blocks
                .into_iter()
                .map(resolve)
                .collect::<Result<_, _>>()?,
            tree: self.tree,
            floating: self.floating,
        })
    }

    /// Check group membership and bounds. At least one terminal must stay docked.
    #[must_use]
    pub(crate) fn valid_floating(&self) -> bool {
        floating::valid(&self.floating, self.blocks.len(), |id| {
            usize::from(id) < self.blocks.len()
        })
    }

    /// Keep the selected panes in order and remap both docked and floating positions.
    /// A tab disappears when its last pane leaves.
    pub fn visible(&self, mut survives: impl FnMut(&T) -> bool) -> Option<Self>
    where
        T: Clone,
    {
        let mut panes = Vec::with_capacity(self.blocks.len());
        let mut indices = Vec::with_capacity(self.blocks.len());
        for name in &self.blocks {
            let index = if survives(name) {
                let next = u8::try_from(panes.len()).ok()?;
                panes.push(name.clone());
                Some(next)
            } else {
                None
            };
            indices.push(index);
        }
        let remap = |id: u8| indices.get(usize::from(id)).copied().flatten();
        Some(Self {
            tree: self.tree.filter_map_panes(remap)?,
            floating: floating::remap(&self.floating, panes.len(), remap),
            name: self.name.clone(),
            automatic_name: self.automatic_name,
            blocks: panes,
        })
    }
}
