use super::registry::{BlockRegistry, RegisteredTerminal};
use crate::{BlockId, CloseId, SessionId, SessionScope};
use std::collections::BTreeSet;

/// One Undo record. Selections of windows and panes use separate key spaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseGroup {
    /// All listed terminals in this session, including detached terminals.
    Session(SessionId),
    /// Every listed pane in the selected windows.
    Windows(CloseId),
    /// A selection within a single window.
    Panes(CloseId),
}

/// Whether a terminal can appear in a catalog or receive a new attachment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    /// Available to commands, even when detached from every tab.
    Listed,
    /// Reserved until this close is restored or expires.
    Held(CloseGroup),
    /// Waiting for process exit. This terminal cannot be restored.
    Closing,
}

/// A command selected a terminal that is absent or already closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("Terminal {0} is not listed")]
pub struct NotListed(pub BlockId);

impl<T, S> BlockRegistry<T, S> {
    /// Terminals eligible for new commands, in catalog order.
    pub fn listed(&self) -> impl Iterator<Item = &RegisteredTerminal<T>> {
        self.terminals()
            .filter(|entry| entry.presence == Presence::Listed)
    }

    /// Look up a terminal that is available for placement or attachment.
    #[must_use]
    pub fn listed_terminal(&self, id: BlockId) -> Option<&RegisteredTerminal<T>> {
        self.terminal(id)
            .filter(|entry| entry.presence == Presence::Listed)
    }

    /// Change only the display label. Return whether the label changed.
    ///
    /// # Errors
    /// Reject absent and hidden terminals.
    pub fn rename(&mut self, id: BlockId, label: Option<String>) -> Result<bool, NotListed> {
        let entry = self
            .terminal_mut(id)
            .filter(|entry| entry.presence == Presence::Listed)
            .ok_or(NotListed(id))?;
        if entry.label == label {
            return Ok(false);
        }
        entry.label = label;
        Ok(true)
    }

    /// Reserve a complete selection for Undo.
    ///
    /// # Errors
    /// If any member is absent or already closed, leave the entire selection unchanged.
    pub fn hold(
        &mut self,
        group: CloseGroup,
        selected: &BTreeSet<BlockId>,
    ) -> Result<(), NotListed> {
        for &id in selected {
            self.listed_terminal(id).ok_or(NotListed(id))?;
        }
        for &id in selected {
            self.terminal_mut(id).ok_or(NotListed(id))?.presence = Presence::Held(group);
        }
        Ok(())
    }

    /// Surviving members of a close, in their former catalog order.
    pub fn held(&self, group: CloseGroup) -> impl Iterator<Item = &RegisteredTerminal<T>> {
        self.terminals()
            .filter(move |entry| entry.presence == Presence::Held(group))
    }

    /// Follow the remaining panes of a window when it moves to another session.
    pub fn place_held(&mut self, group: CloseGroup, scope: SessionScope) {
        self.visit_terminals_mut(|entry| {
            if entry.presence == Presence::Held(group) {
                entry.scope = scope;
            }
        });
    }

    /// Return the surviving terminals to the catalog.
    pub fn restore(&mut self, group: CloseGroup) -> Vec<BlockId> {
        self.finish(group, Presence::Listed)
    }

    /// Retire the surviving terminals and keep their IDs until process exit.
    pub fn expire(&mut self, group: CloseGroup) -> Vec<BlockId> {
        self.finish(group, Presence::Closing)
    }

    fn finish(&mut self, group: CloseGroup, next: Presence) -> Vec<BlockId> {
        let mut ids = Vec::new();
        self.visit_terminals_mut(|entry| {
            if entry.presence == Presence::Held(group) {
                entry.presence = next;
                ids.push(entry.binding.process.block);
            }
        });
        ids
    }

    /// Permanently close a listed terminal without an Undo reservation.
    pub fn close(&mut self, id: BlockId) -> Option<&RegisteredTerminal<T>> {
        let terminal = self
            .terminal_mut(id)
            .filter(|entry| entry.presence == Presence::Listed)?;
        terminal.presence = Presence::Closing;
        Some(terminal)
    }
}
