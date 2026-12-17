use super::Workspace;
use crate::Result;
use crate::block::label::{Completion, PaneLabel, Rename};
use crate::host::HostSnapshot;
use crate::session::structure::Rejection;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::{BlockId, ProcessRef};
use std::collections::HashMap;
use std::mem;

#[derive(Default)]
pub(super) struct Labels {
    tracked: HashMap<BlockId, Tracked>,
    changes: LabelChanges,
}

struct Tracked {
    process: ProcessRef,
    label: PaneLabel,
}

/// Label changes that affect the view after a catalog update.
#[derive(Default)]
pub struct LabelChanges {
    /// A label changed in the catalog.
    pub changed: bool,
    /// The host restarted with a rename pending.
    pub interrupted: bool,
}

impl Labels {
    pub(super) fn observe(
        &mut self,
        previous: Option<&HostSnapshot>,
        latest: &HostSnapshot,
        same_run: bool,
    ) {
        let version = &latest.catalog.version;
        if !same_run {
            self.changes.interrupted |= self
                .tracked
                .values()
                .any(|name| name.label.in_flight().is_some());
            self.tracked.clear();
        }
        self.tracked.retain(|&block, name| {
            latest.catalog.terminal(block).is_some_and(|terminal| {
                if terminal.process(version.epoch) != name.process {
                    return false;
                }
                self.changes.changed |= name.label.observe(version, terminal.label.as_deref());
                true
            })
        });
        if let Some(previous) = previous {
            self.changes.changed |= latest.catalog.terminals.iter().any(|terminal| {
                !self.tracked.contains_key(&terminal.block_id)
                    && previous
                        .catalog
                        .terminal(terminal.block_id)
                        .is_some_and(|old| old.label != terminal.label)
            });
        }
    }
}

impl Workspace {
    /// Display the proposed label until the host confirms or rejects it.
    #[must_use]
    pub fn visible_label(&self, process: ProcessRef) -> Option<&str> {
        if let Some(name) = self.labels.tracked.get(&process.block)
            && name.process == process
        {
            return name.label.visible();
        }
        self.block(process.block)
            .filter(|block| block.process == process)?
            .label
    }

    /// Report label changes and interrupted edits once.
    pub fn take_label_changes(&mut self) -> LabelChanges {
        mem::take(&mut self.labels.changes)
    }

    /// Return the label edit waiting for a simulated host reply.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub fn pending_rename(&self, process: ProcessRef) -> Option<&Rename> {
        let name = self.labels.tracked.get(&process.block)?;
        (name.process == process)
            .then(|| name.label.in_flight())
            .flatten()
    }

    pub(super) fn propose_label(
        &mut self,
        process: ProcessRef,
        label: Option<String>,
    ) -> Result<Option<Rename>, Rejection> {
        let current = *self.live_version().ok_or(Rejection::Disconnected)?;
        let block = self
            .live_block(process.block)
            .filter(|block| block.process == process)
            .ok_or(Rejection::TabChanged)?;
        let confirmed = block.label.map(str::to_owned);
        let name = self
            .labels
            .tracked
            .entry(process.block)
            .or_insert_with(|| Tracked {
                process,
                label: PaneLabel::new(confirmed),
            });
        Ok(name.label.propose(process, label, &current))
    }

    pub(super) fn settle_label(
        &mut self,
        request: &Rename,
        result: Result<CatalogVersion>,
    ) -> Option<Completion> {
        let version = self.version().copied();
        let name = self.labels.tracked.get_mut(&request.process().block)?;
        name.label.finish(request, result, version.as_ref())
    }
}
