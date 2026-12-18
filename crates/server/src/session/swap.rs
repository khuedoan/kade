//! Exchange the blocks in two layout slots.

use super::directory::WindowChange;
use super::focus;
use super::store::{Edit, WriterState};
use crate::{Error, Result};
use kade_protocol::api::block::PlacedPane;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::WindowView;
use std::mem;

#[derive(serde::Serialize)]
pub(crate) struct SwapPanes {
    pub(crate) at: CatalogVersion,
    pub(crate) first: PlacedPane,
    pub(crate) second: PlacedPane,
}

struct PaneSlot {
    window: usize,
    pane: usize,
    floating: Option<usize>,
}

impl SwapPanes {
    pub(super) fn apply(self, edit: &mut Edit, writer: &WriterState) -> Result<()> {
        let state = edit.state();
        if self.first.process.block == self.second.process.block {
            return Err(Error::Invalid("duplicate swap pane"));
        }
        let first = state.visible_terminal(self.first.process)?;
        let second = state.visible_terminal(self.second.process)?;
        if first.scope != second.scope {
            return Err(Error::Conflict("Swap panes in the same session"));
        }

        if !state.version.observes(&self.at) {
            return Err(Error::Stale("Workspace changed before the swap"));
        }

        edit.edit_placement(first.scope, writer, |draft| {
            let windows = &mut draft.entries;
            let first = PaneSlot::resolve(windows, self.first)?;
            let second = PaneSlot::resolve(windows, self.second)?;
            if first.window == second.window {
                let window = &mut windows[first.window];
                window.layout.blocks.swap(first.pane, second.pane);
                let focused = window.focus.focused_block_id;
                let movement = if focused == self.first.process.block {
                    Some((&first, &second))
                } else if focused == self.second.process.block {
                    Some((&second, &first))
                } else {
                    None
                };
                if let Some((from, to)) = movement {
                    if from.floating.is_some() != to.floating.is_some() {
                        window.focus.zoomed_block_id = None;
                    }
                    if window.focus.is_active {
                        to.show_group(window);
                    }
                }
            } else {
                let [left, right] = windows
                    .get_disjoint_mut([first.window, second.window])
                    .expect("distinct resolved windows");
                let a = &mut left.layout.blocks[first.pane];
                let b = &mut right.layout.blocks[second.pane];
                let follow = if left.focus.is_active && left.focus.focused_block_id == *a {
                    Some((&second, *a))
                } else if right.focus.is_active && right.focus.focused_block_id == *b {
                    Some((&first, *b))
                } else {
                    None
                };
                focus::replace_block(&mut left.focus, *a, *b);
                focus::replace_block(&mut right.focus, *b, *a);
                mem::swap(a, b);
                if let Some((destination, block)) = follow {
                    destination.show_group(&mut windows[destination.window]);
                    focus::select(windows, destination.window, block, false);
                }
                return Ok(WindowChange::Exchanged(self.first, self.second));
            }
            Ok(WindowChange::Layout)
        })
    }
}

impl PaneSlot {
    fn resolve(windows: &[WindowView], target: PlacedPane) -> Result<Self> {
        let window = windows
            .iter()
            .position(|window| window.id == target.window)
            .ok_or(Error::Missing("swap window"))?;
        let layout = &windows[window].layout;
        let pane = layout
            .blocks
            .iter()
            .position(|&block| block == target.process.block)
            .ok_or(Error::Stale("Pane is no longer in this tab"))?;
        let index = pane.try_into()?;
        let floating = layout
            .floating
            .iter()
            .position(|group| group.contains(index));
        Ok(Self {
            window,
            pane,
            floating,
        })
    }

    fn show_group(&self, window: &mut WindowView) {
        if let Some(index) = self.floating {
            window.layout.floating[index].minimized = false;
        }
    }
}
