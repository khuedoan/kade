//! Resolve window IDs and block handles against live windows and reservations held for Undo.

use crate::session::store::WriterState;
use crate::session::{RunningTerminal, Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::{LayoutEdit, WindowLayout, WindowView};
use kade_protocol::names::next_tab_name;
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use kade_session::SessionScope;
use kade_session::window::selection::WindowIdUse;
use std::collections::BTreeSet;

/// Reservations stay live while the host stages an edit to open windows.
pub(super) struct WindowDraft<'state> {
    pub(super) state: &'state Workspace,
    pub(super) writer: &'state WriterState,
    pub(super) entries: Vec<WindowView>,
}

impl Workspace {
    pub(super) fn target_block(&self, target: &ProcessRef) -> Result<BlockId> {
        self.blocks
            .resolve(*target)
            .map(|_| target.block)
            .ok_or(Error::Replaced)
    }
}

impl Sessions {
    pub(crate) fn edit_layout(&self, id: WindowId, edit: &LayoutEdit) -> Result<CatalogVersion> {
        self.edit_window(id, |state, _, tab, _| {
            let layout = &mut tab.tree;
            let index = |target: &ProcessRef| {
                let block = state.target_block(target)?;
                Ok(tab
                    .blocks
                    .iter()
                    .position(|pane| *pane == block)
                    .ok_or(Error::Stale("Pane is no longer in this tab"))?
                    .try_into()?)
            };
            edit.apply(
                layout,
                &mut tab.floating,
                state.settings.split_policy,
                index,
            )
        })
    }
}

impl WindowDraft<'_> {
    pub(super) fn check_new_window(&self, id: WindowId, scope: SessionScope) -> Result<()> {
        self.writer.check_new_window(self.state, id, scope, 0)
    }

    pub(super) fn window_mut(&mut self, id: WindowId) -> Option<&mut WindowView> {
        self.entries.iter_mut().find(|tab| tab.id == id)
    }

    pub(super) fn reply(&self, tab: &WindowView) -> WindowView {
        let mut reply = tab.clone();
        reply.focus.is_active =
            self.state.directory.active(&self.entries, tab.session) == Some(tab.id);
        reply
    }
}

impl Workspace {
    pub(super) fn resolve_tab(
        &self,
        tab: WindowLayout<ProcessRef>,
    ) -> Result<WindowLayout<BlockId>> {
        let tab = tab.try_map_blocks(|target| self.target_block(&target))?;
        tab.validate()?;
        for &block in &tab.blocks {
            self.block(block)?;
        }
        Ok(tab)
    }

    pub(super) fn block(&self, id: BlockId) -> Result<&RunningTerminal> {
        self.blocks
            .listed_terminal(id)
            .ok_or(Error::Missing("block"))
    }

    pub(super) fn placement(&self, block: BlockId) -> Option<&WindowView> {
        self.directory
            .windows()
            .find(|entry| entry.layout.blocks.contains(&block))
    }

    fn tab_id_use(&self, id: WindowId) -> WindowIdUse {
        WindowIdUse::resolve(
            self.directory.window(id).is_some()
                || self.file_windows.iter().any(|window| window.id == id),
            self.has_closed_tab(id),
            self.partial_windows().any(|entry| entry.id == id),
        )
    }

    pub(super) fn check_window_id(&self, id: WindowId) -> Result<()> {
        match self.tab_id_use(id) {
            WindowIdUse::Live => Err(Error::Conflict("Window ID is already in use")),
            WindowIdUse::ReservedForUndo => Err(Error::TabReserved),
            WindowIdUse::Available => Ok(()),
        }
    }

    pub(super) fn check_host_tab_slots(&self, pending: usize, added: usize) -> Result<()> {
        let limit = self.settings.max_tabs;
        if limit.is_limited() {
            let occupied = self
                .directory
                .windows()
                .chain(self.reserved_windows())
                .map(|tab| tab.id)
                .collect::<BTreeSet<_>>()
                .len();
            if !limit.allows(occupied + pending, added) {
                return Err(Error::Limit("Host tab"));
            }
        }
        Ok(())
    }

    pub(super) fn check_tab_scope(
        &self,
        scope: SessionScope,
        pending: usize,
        added: usize,
    ) -> Result<()> {
        let live = self
            .directory
            .scope_windows(scope)
            .unwrap_or_default()
            .len();
        if !self
            .settings
            .max_tabs_per_session
            .allows(live + pending, added)
        {
            return Err(Error::Limit("Session tab"));
        }
        Ok(())
    }

    pub(super) fn next_tab_name(&self, session: Option<SessionId>) -> String {
        next_tab_name(
            self.directory
                .scope_windows(session.into())
                .unwrap_or_default()
                .iter()
                .chain(
                    self.reserved_windows()
                        .filter(|entry| entry.session == session),
                )
                .map(|entry| entry.layout.name.as_str()),
        )
    }
}
