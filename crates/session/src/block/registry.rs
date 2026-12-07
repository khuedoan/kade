use super::Presence;
use crate::{BlockId, BootId, ProcessId, ProcessRef, SessionScope, TerminalBinding};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A resource cannot start until all its keys are free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StartConflict {
    /// The host already has this block ID.
    #[error("Block already exists")]
    Block,
    /// A running terminal has the requested name or process ID.
    #[error("Terminal already exists")]
    Terminal,
}

/// The catalog data needed when a process first becomes available.
pub struct NewTerminal {
    /// Name and exact process on the current host run.
    pub binding: TerminalBinding,
    /// Initial membership, including when detached from every window.
    pub scope: SessionScope,
    /// Optional name displayed instead of the handle.
    pub label: Option<String>,
    /// Insert after this terminal in catalog order. Append if it is absent.
    pub after: Option<BlockId>,
}

/// A terminal keeps its identity and resource until its process exits.
#[derive(Clone)]
#[non_exhaustive]
pub struct RegisteredTerminal<T> {
    /// Process identity and name assigned at launch.
    pub binding: TerminalBinding,
    /// Current display name, independent of the handle used by commands.
    pub label: Option<String>,
    /// Session membership, including while detached from every tab.
    pub scope: SessionScope,
    /// Whether this terminal accepts new commands or can return on Undo.
    pub presence: Presence,
    /// Process handle owned by the host.
    pub value: T,
}

/// A service has no process address, terminal name or tab placement.
#[derive(Clone)]
#[non_exhaustive]
pub struct RegisteredService<S> {
    /// Session that controls the lifetime of this service.
    pub scope: SessionScope,
    /// Provider resource acquired by the host.
    pub value: S,
}

#[derive(Clone)]
enum Block<T, S> {
    Terminal(RegisteredTerminal<T>),
    Service(RegisteredService<S>),
}

/// All resources on one host share one ID space.
#[derive(Clone)]
pub struct BlockRegistry<T, S> {
    boot: BootId,
    blocks: BTreeMap<BlockId, Block<T, S>>,
    names: BTreeMap<Arc<str>, BlockId>,
    processes: BTreeSet<ProcessId>,
    order: Vec<BlockId>,
}

impl<T, S> BlockRegistry<T, S> {
    /// Start a host without resources.
    #[must_use]
    pub const fn new(boot: BootId) -> Self {
        Self {
            boot,
            blocks: BTreeMap::new(),
            names: BTreeMap::new(),
            processes: BTreeSet::new(),
            order: Vec::new(),
        }
    }

    /// Register a resource that the caller has already acquired.
    ///
    /// # Errors
    /// Reject an ID that the host already uses.
    pub fn insert_service(
        &mut self,
        id: BlockId,
        scope: SessionScope,
        value: S,
    ) -> Result<(), StartConflict> {
        let Entry::Vacant(slot) = self.blocks.entry(id) else {
            return Err(StartConflict::Block);
        };
        slot.insert(Block::Service(RegisteredService { scope, value }));
        Ok(())
    }

    /// Look up a service without accepting a terminal ID.
    #[must_use]
    pub fn service(&self, id: BlockId) -> Option<&RegisteredService<S>> {
        match self.blocks.get(&id)? {
            Block::Service(service) => Some(service),
            Block::Terminal(_) => None,
        }
    }

    /// Enumerate services and their owners in ID order.
    pub fn services(&self) -> impl Iterator<Item = (BlockId, &RegisteredService<S>)> {
        self.blocks.iter().filter_map(|(&id, block)| match block {
            Block::Service(service) => Some((id, service)),
            Block::Terminal(_) => None,
        })
    }

    /// Release a service. A terminal with the same ID is never affected.
    pub fn remove_service(&mut self, id: BlockId) -> Option<S> {
        self.service(id)?;
        let Block::Service(service) = self.blocks.remove(&id)? else {
            unreachable!()
        };
        Some(service.value)
    }

    /// Find an exact owner. Missing blocks have no scope.
    #[must_use]
    pub fn scope(&self, id: BlockId) -> Option<SessionScope> {
        Some(match self.blocks.get(&id)? {
            Block::Terminal(terminal) => terminal.scope,
            Block::Service(service) => service.scope,
        })
    }

    /// Move a resource without changing its identity or lifetime.
    pub fn place(&mut self, id: BlockId, scope: SessionScope) {
        match self.blocks.get_mut(&id) {
            Some(Block::Terminal(terminal)) => terminal.scope = scope,
            Some(Block::Service(service)) => service.scope = scope,
            None => (),
        }
    }

    /// Check every key before starting a new terminal.
    ///
    /// # Errors
    /// Reject a different host run or a name, block or process ID that is in use.
    pub fn check_start(&self, terminal: &TerminalBinding) -> Result<(), StartConflict> {
        let address = terminal.process;
        if address.boot != self.boot
            || self.names.contains_key(terminal.name.as_str())
            || self.processes.contains(&address.process)
        {
            return Err(StartConflict::Terminal);
        }
        if self.blocks.contains_key(&address.block) {
            return Err(StartConflict::Block);
        }
        Ok(())
    }

    /// Install a process acquired outside the host transaction.
    ///
    /// # Errors
    /// Reject a different host run or a key taken during startup.
    pub fn insert_terminal(&mut self, new: NewTerminal, value: T) -> Result<(), StartConflict> {
        self.check_start(&new.binding)?;
        let address = new.binding.process;
        let index = new
            .after
            .and_then(|anchor| {
                let start = self.order.iter().position(|&id| id == anchor)?;
                self.order
                    .iter()
                    .enumerate()
                    .skip(start + 1)
                    .find_map(|(i, &id)| self.listed_terminal(id).map(|_| i))
            })
            .unwrap_or(self.order.len());
        self.order.insert(index, address.block);
        self.names
            .insert(Arc::from(new.binding.name.as_str()), address.block);
        self.processes.insert(address.process);
        self.blocks.insert(
            address.block,
            Block::Terminal(RegisteredTerminal {
                binding: new.binding,
                label: new.label,
                scope: new.scope,
                presence: Presence::Listed,
                value,
            }),
        );
        Ok(())
    }

    /// Find a process, including one held for Undo or waiting for exit.
    #[must_use]
    pub fn terminal(&self, id: BlockId) -> Option<&RegisteredTerminal<T>> {
        match self.blocks.get(&id)? {
            Block::Terminal(terminal) => Some(terminal),
            Block::Service(_) => None,
        }
    }

    pub(super) fn terminal_mut(&mut self, id: BlockId) -> Option<&mut RegisteredTerminal<T>> {
        match self.blocks.get_mut(&id)? {
            Block::Terminal(terminal) => Some(terminal),
            Block::Service(_) => None,
        }
    }

    /// Look up the current process by name, including a name reserved for Undo.
    #[must_use]
    pub fn named(&self, name: &str) -> Option<&RegisteredTerminal<T>> {
        self.terminal(*self.names.get(name)?)
    }

    /// Reject a different host run or a replacement process.
    #[must_use]
    pub fn resolve(&self, address: ProcessRef) -> Option<&RegisteredTerminal<T>> {
        self.terminal(address.block)
            .filter(|entry| entry.binding.process == address)
    }

    /// An exit from a previous process cannot remove a replacement.
    pub fn remove(&mut self, address: ProcessRef) -> Option<RegisteredTerminal<T>> {
        self.resolve(address)?;
        let Block::Terminal(terminal) = self.blocks.remove(&address.block)? else {
            unreachable!()
        };
        self.names.remove(terminal.binding.name.as_str());
        self.processes.remove(&address.process);
        self.order.retain(|id| *id != address.block);
        Some(terminal)
    }

    /// Visit every process in catalog order, including held and closing terminals.
    pub fn terminals(&self) -> impl Iterator<Item = &RegisteredTerminal<T>> {
        self.order.iter().filter_map(|&id| self.terminal(id))
    }

    pub(super) fn visit_terminals_mut(
        &mut self,
        mut visit: impl FnMut(&mut RegisteredTerminal<T>),
    ) {
        for id in &self.order {
            if let Some(Block::Terminal(terminal)) = self.blocks.get_mut(id) {
                visit(terminal);
            }
        }
    }

    /// Count all processes that still occupy a host slot.
    #[must_use]
    pub const fn terminal_count(&self) -> usize {
        self.order.len()
    }

    /// Check whether the host owns any resources.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}
