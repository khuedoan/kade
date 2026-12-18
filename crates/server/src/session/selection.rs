//! Validate the full selection under the catalog lock before changing any window.

use super::undo::{ClosedGroup, UndoClose};
use crate::events::{PaneChange, WorkspaceEvent};
use crate::session::store::WriterState;
use crate::session::window_registry::WindowDraft;
use crate::session::{Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::api::window::WindowView;
use kade_protocol::{CloseId, SessionId};
use kade_session::window::selection::{WindowError, move_anchor, move_windows, selection_indices};
use kade_session::{SessionScope, WindowId};

impl WindowDraft<'_> {
    pub(super) fn insertion_index(&self, before: Option<WindowId>) -> Result<Option<usize>> {
        before
            .map(|id| {
                self.entries
                    .iter()
                    .position(|tab| tab.id == id)
                    .ok_or(Error::Tab(WindowError::UnknownDestination))
            })
            .transpose()
    }

    fn move_windows(&mut self, selection: &[WindowId], before: Option<WindowId>) -> Result<()> {
        let indices = selection_indices(self.entries.iter().map(|window| &window.id), selection)?;
        let before = before
            .map(|id| move_anchor(&self.entries, selection, id))
            .transpose()?;
        let moved = move_windows(&mut self.entries, &indices, before)?;
        let directory = &self.state.directory;
        self.entries[moved].sort_by_key(|window| {
            directory
                .catalog_windows()
                .position(|entry| entry.id == window.id)
        });
        Ok(())
    }
}

pub(super) struct Transfer {
    windows: Vec<WindowView>,
    moved: Vec<usize>,
    destination: SessionScope,
}

impl Transfer {
    fn prepare(
        state: &Workspace,
        writer: &WriterState,
        selection: &[WindowId],
        destination: SessionScope,
    ) -> Result<Option<Self>> {
        let windows = state.directory.to_vec();
        let mut moved = selection_indices(windows.iter().map(|window| &window.id), selection)?;
        state.check_session(destination.id())?;
        moved.retain(|&index| windows[index].session != destination.id());
        writer.check_tab_scope(state, destination, moved.len())?;
        Ok((!moved.is_empty()).then_some(Self {
            windows,
            moved,
            destination,
        }))
    }

    pub(super) fn apply(mut self, state: &mut Workspace) -> Vec<WorkspaceEvent> {
        let mut events = Vec::new();
        for index in self.moved {
            let window = &mut self.windows[index];
            let previous_session = window.session;
            window.session = self.destination.id();
            window.focus.is_active = false;
            for &block in &window.layout.blocks {
                if let Some(terminal) = state.blocks.terminal(block) {
                    events.push(WorkspaceEvent::Pane {
                        binding: terminal.binding.clone(),
                        session: window.session,
                        change: PaneChange::Transferred { previous_session },
                    });
                }
                state.blocks.place(block, self.destination);
            }
            state.transfer_held_panes(window.id, self.destination);
        }
        state.directory.replace_windows(self.windows);
        events
    }
}

impl Sessions {
    pub(crate) fn move_windows(
        &self,
        selection: &[WindowId],
        before: Option<WindowId>,
    ) -> Result<()> {
        self.edit_windows(|windows| windows.move_windows(selection, before))
    }

    pub(crate) fn transfer_windows(
        &self,
        selection: &[WindowId],
        session: Option<SessionId>,
    ) -> Result<Vec<WindowView>> {
        let transferred = self.transact(|edit, writer| {
            if let Some(transfer) =
                Transfer::prepare(edit.state(), writer, selection, session.into())?
            {
                edit.transfer(transfer);
            }
            Ok(edit
                .state()
                .directory
                .windows()
                .filter(|window| selection.contains(&window.id))
                .cloned()
                .collect())
        })?;
        Ok(transferred.value)
    }
}

impl Workspace {
    pub(super) fn close_windows(
        &mut self,
        selection: &[WindowId],
        close: CloseId,
    ) -> Result<ClosedGroup> {
        let indices =
            selection_indices(self.directory.windows().map(|window| &window.id), selection)?;
        let mut windows = self.directory.to_vec();
        let closed: Vec<_> = {
            let mut index = 0..;
            windows
                .extract_if(.., |_| {
                    indices.contains(&index.next().expect("window index"))
                })
                .collect()
        };
        let hidden = closed
            .iter()
            .flat_map(|window| window.layout.blocks.iter().copied())
            .collect();
        self.directory.replace_windows(windows);
        Ok(ClosedGroup {
            change: UndoClose::Windows(close, closed),
            blocks: hidden,
        })
    }
}
