//! Placement changes leave the terminal process running.

use super::directory::WindowChange;
use super::store::{Edit, WriterState};
use super::window_registry::WindowDraft;
use super::{Sessions, Workspace, focus};
use crate::admission::Admission;
use crate::{Error, Result};
use kade_protocol::ProcessRef;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, SplitAxis, SplitSide, WindowView, floating,
};
use kade_session::{BlockId, SessionScope, WindowFocus, WindowId};

#[derive(serde::Serialize)]
pub(crate) struct MovePane {
    pub(crate) pane: ProcessRef,
    pub(crate) from: MoveSource,
    pub(crate) focus: MoveFocus,
    pub(crate) to: MoveDestination,
}

impl MovePane {
    pub(super) fn apply(
        self,
        edit: &mut Edit,
        writer: &WriterState,
    ) -> Result<(WindowView, TerminalBinding)> {
        let terminal = edit.state().visible_terminal(self.pane)?;
        let scope = terminal.scope;
        let binding = terminal.binding.clone();
        for anchor in self.to.anchors() {
            edit.state().visible_terminal(anchor)?;
        }
        if let MoveDestination::Split(split) = self.to
            && edit
                .state()
                .directory
                .window(split.id)
                .is_some_and(|tab| tab.session != scope.id())
        {
            return Err(Error::Conflict(
                "Move the whole window to transfer blocks between sessions",
            ));
        }
        edit.edit_placement(scope, writer, |windows| self.place(windows, scope))?;
        let destination = edit
            .state()
            .directory
            .window(self.to.id())
            .ok_or(Error::Stale("Destination tab closed"))?;
        Ok((destination.clone(), binding))
    }

    fn place(&self, windows: &mut WindowDraft<'_>, scope: SessionScope) -> Result<WindowChange> {
        let pane = self.pane.block;
        let source = windows
            .entries
            .iter()
            .find(|tab| tab.layout.blocks.contains(&pane));
        let current = source.map_or(MoveSource::Detached, |tab| MoveSource::Window(tab.id));
        if self.from != current {
            if source.is_some_and(|tab| self.to.matches(tab, pane)) {
                return Ok(WindowChange::Layout);
            }
            return Err(Error::Stale("Pane placement changed"));
        }

        let original = source
            .filter(|tab| self.focus == MoveFocus::Follow || tab.id == self.to.id())
            .map(|tab| tab.focus);
        let (change, zoomed) = match self.to {
            MoveDestination::NewWindow { id } => {
                if self.from == MoveSource::Window(id) {
                    return Err(Error::Unsupported("Select another tab"));
                }
                if source.is_some_and(|tab| tab.layout.blocks.len() <= 1) {
                    return Err(Error::Unsupported("Select a pane in a split tab"));
                }
                windows.check_new_window(id, scope)?;
                windows
                    .entries
                    .push(windows.state.new_window(id, pane, scope.id()));
                if let MoveSource::Window(from) = self.from {
                    windows.unplace(from, pane)?;
                }
                (WindowChange::Added(id), false)
            }
            MoveDestination::Split(split) => {
                let zoomed = windows.insert_pane(pane, split, original)?;
                let change = match self.from {
                    MoveSource::Window(from) if from != split.id => windows.unplace(from, pane)?,
                    _ => WindowChange::Layout,
                };
                (change, zoomed)
            }
        };
        if original.is_some_and(|focus| focus.focused_block_id == pane) {
            let index = windows
                .entries
                .iter()
                .position(|tab| tab.id == self.to.id())
                .ok_or(Error::Stale("Destination tab closed"))?;
            focus::select(&mut windows.entries, index, pane, zoomed);
        }
        Ok(change)
    }
}

impl WindowDraft<'_> {
    fn insert_pane(
        &mut self,
        pane: BlockId,
        split: MoveSplit,
        source: Option<WindowFocus>,
    ) -> Result<bool> {
        let policy = self.state.settings.split_policy;
        let destination = self
            .window_mut(split.id)
            .ok_or(Error::Stale("Destination tab closed"))?;
        let layout = &mut destination.layout;
        let plan = split
            .plan(layout, pane)
            .ok_or(Error::Stale("Select another pane in the destination tab"))?;
        let same_window = layout.blocks.contains(&pane);
        let keep_zoom = same_window
            && source.is_some_and(|focus| focus.zoomed_block_id == Some(pane))
            && plan.same_layer(&layout.floating);
        plan.apply(&mut layout.tree, &mut layout.floating, policy)?;
        if !same_window {
            layout.blocks.push(pane);
        }
        if !layout.tree.valid_for(layout.blocks.len()) {
            return Err(Error::LayoutLimit);
        }
        if source.is_some_and(|focus| focus.focused_block_id == pane) {
            floating::raise(&mut layout.floating, plan.pane);
        }
        Ok(keep_zoom)
    }

    fn unplace(&mut self, from: WindowId, pane: BlockId) -> Result<WindowChange> {
        let source = self
            .window_mut(from)
            .ok_or(Error::Stale("Source tab closed"))?;
        if !source.layout.blocks.contains(&pane) {
            return Err(Error::Stale("Pane moved or closed"));
        }
        if Workspace::remove_from_layout(source, pane) {
            Ok(WindowChange::Layout)
        } else {
            self.entries.retain(|entry| entry.id != from);
            Ok(WindowChange::Removed(from))
        }
    }
}

impl Sessions {
    pub(crate) fn detach_block(&self, block: BlockId, from: WindowId) -> Result<()> {
        self.transact(|edit, writer| {
            let scope = edit.state().block(block)?.scope;
            if edit.state().placement(block).is_none() {
                return Ok(());
            }
            edit.edit_placement(scope, writer, |windows| windows.unplace(from, block))
        })?;
        Ok(())
    }

    pub(crate) fn place_block(
        &self,
        block: BlockId,
        to: WindowId,
        axis: SplitAxis,
    ) -> Result<WindowView> {
        self.transact(|edit, writer| {
            let pane = edit.state().block(block)?.binding.process;
            if let Some(entry) = edit.state().placement(block) {
                if entry.id != to {
                    return Err(Error::Conflict("Block is already placed"));
                }
                return Ok(entry.clone());
            }
            let movement = MovePane {
                pane,
                from: MoveSource::Detached,
                focus: MoveFocus::Keep,
                to: MoveDestination::Split(MoveSplit {
                    id: to,
                    axis,
                    side: SplitSide::After,
                    anchor: None,
                    ratio: None,
                }),
            };
            let (destination, _) = movement.apply(edit, writer)?;
            Ok(destination)
        })
        .map(|commit| commit.value)
    }

    pub(crate) fn close_block(&self, access: &Admission, block: BlockId) -> Result<()> {
        self.transact(|edit, _| {
            let state = edit.state();
            if state.blocks.service(block).is_some() {
                state.service(access, block)?;
                edit.remove_service(block);
                return Ok(());
            }
            state.block(block)?;
            if state.placement(block).is_some() {
                return Err(Error::Conflict("Detach the block before closing it"));
            }
            edit.retire_terminal(block)?;
            Ok(())
        })?;
        Ok(())
    }
}
