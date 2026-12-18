use super::focus;
use crate::session::Workspace;
use crate::session::undo::{ClosedGroup, UndoClose};
use crate::{Error, Result};
use kade_protocol::api::window::{MAX_PANES_PER_WINDOW, WindowView};
use kade_protocol::{CloseId, ProcessRef, WindowId};
use kade_session::{BlockId, WindowFocus};
use std::collections::BTreeSet;

#[derive(Clone)]
pub(crate) struct ClosedPanes {
    pub(crate) id: CloseId,
    pub(crate) original: WindowView,
    focus_after_close: Option<WindowFocus>,
}

fn distinct_blocks(state: &Workspace, targets: &[ProcessRef]) -> Result<BTreeSet<BlockId>> {
    let blocks = targets
        .iter()
        .map(|target| state.target_block(target))
        .collect::<Result<BTreeSet<_>>>()?;
    if blocks.len() != targets.len() {
        return Err(Error::Invalid("duplicate pane"));
    }
    Ok(blocks)
}

impl Workspace {
    pub(super) fn close_panes(
        &mut self,
        source: WindowId,
        terminals: &[ProcessRef],
        close: CloseId,
    ) -> Result<ClosedGroup> {
        if terminals.is_empty() || terminals.len() > MAX_PANES_PER_WINDOW {
            return Err(Error::Invalid("pane selection"));
        }
        let selected = distinct_blocks(self, terminals)?;

        let window_index = self
            .directory
            .window_index(source)
            .ok_or(Error::Missing("window"))?;
        let mut windows = self.directory.to_vec();
        let original = windows[window_index].clone();
        if !selected
            .iter()
            .all(|block| original.layout.blocks.contains(block))
        {
            return Err(Error::Stale("Pane is no longer in this tab"));
        }
        match original.layout.visible(|pane| !selected.contains(pane)) {
            Some(remaining) => windows[window_index].layout = remaining,
            None => {
                windows.remove(window_index);
            }
        }
        self.directory.replace_windows(windows);
        Ok(ClosedGroup {
            change: UndoClose::Panes(ClosedPanes {
                id: close,
                original,
                focus_after_close: self.directory.window(source).map(|tab| tab.focus),
            }),
            blocks: selected,
        })
    }
}

impl ClosedPanes {
    pub(super) fn replace_neighbor(&mut self, outgoing: BlockId, incoming: BlockId) {
        let slots = &mut self.original.layout.blocks;
        let Some(index) = slots.iter().position(|&id| id == outgoing) else {
            return;
        };
        if let Some(previous) = slots.iter().position(|&id| id == incoming) {
            slots.swap(index, previous);
        } else {
            slots[index] = incoming;
        }
        focus::replace_block(&mut self.original.focus, outgoing, incoming);
    }

    pub(crate) fn restore(
        &self,
        state: &Workspace,
        windows: &mut Vec<WindowView>,
        panes: &[BlockId],
    ) -> Result<()> {
        state.check_session(self.original.session)?;
        if let Some(index) = state.directory.window_index(self.original.id) {
            let current = &mut windows[index];
            current.layout = current
                .layout
                .restore_panes(&self.original.layout, panes)
                .ok_or(Error::LayoutLimit)?;
            if self.focus_after_close.is_some_and(|closed| {
                closed.focused_block_id == current.focus.focused_block_id
                    && closed.zoomed_block_id == current.focus.zoomed_block_id
            }) {
                current.focus.focused_block_id = self.original.focus.focused_block_id;
                current.focus.zoomed_block_id = self.original.focus.zoomed_block_id;
            }
        } else {
            if state.has_closed_tab(self.original.id) {
                return Err(Error::Conflict(
                    "Restore the original tab before restoring this pane",
                ));
            }

            let tab = self
                .original
                .layout
                .visible(|block| panes.contains(block))
                .ok_or(Error::Stale("All closed panes have exited"))?;
            let original = WindowView {
                layout: tab,
                id: self.original.id,
                focus: self.original.focus,
                session: self.original.session,
            };
            let position = state.directory.restore_window_index(original.id, windows);
            windows.insert(position, original);
        }

        Ok(())
    }
}
