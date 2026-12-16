//! Reconcile a pane label with catalog updates and independent command replies.

use crate::{Error, Result};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::{BootId, ProcessRef};
use std::sync::Arc;

/// One change bound to the process and host run that admitted it.
#[derive(Clone)]
pub struct Rename(Arc<Change>);

struct Change {
    process: ProcessRef,
    epoch: BootId,
    label: Option<String>,
}

impl Rename {
    /// The process that owns this name.
    #[must_use]
    pub fn process(&self) -> ProcessRef {
        self.0.process
    }

    /// The proposed name. None restores the automatic title.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.0.label.as_deref()
    }

    /// The host run that must receive this request.
    #[must_use]
    pub fn epoch(&self) -> BootId {
        self.0.epoch
    }

    /// Distinguish repeated submissions of the same text.
    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The last confirmed name and at most one edit behind the active request.
pub struct PaneLabel {
    confirmed: Option<String>,
    ahead: Option<CatalogVersion>,
    pending: Option<Pending>,
}

struct Pending {
    sent: Rename,
    queued: Option<Queued>,
}

struct Queued {
    label: Option<String>,
    visible_revision: u64,
}

impl Queued {
    fn should_send(&self, sent: Option<&str>, confirmed: Option<&str>, saved: Option<u64>) -> bool {
        self.label.as_deref() != sent
            || (self.label.as_deref() != confirmed
                && saved.is_some_and(|revision| self.visible_revision >= revision))
    }
}

/// The outcome of a matching reply.
pub struct Completion {
    /// Whether the reply changed the durable name.
    pub changed: Result<bool>,
    /// Send this edit once after the previous request ends.
    pub next: Option<Rename>,
}

impl PaneLabel {
    /// Start with the last known name.
    #[must_use]
    pub const fn new(confirmed: Option<String>) -> Self {
        Self {
            confirmed,
            ahead: None,
            pending: None,
        }
    }

    /// Include the most recent proposal, even if the host has not replied.
    #[must_use]
    pub fn visible(&self) -> Option<&str> {
        let Some(active) = &self.pending else {
            return self.saved();
        };
        active
            .queued
            .as_ref()
            .map_or_else(|| active.sent.label(), |next| next.label.as_deref())
    }

    /// The value to store in a checkpoint.
    #[must_use]
    pub fn saved(&self) -> Option<&str> {
        self.confirmed.as_deref()
    }

    /// The request that can currently change the confirmed name.
    #[must_use]
    pub fn in_flight(&self) -> Option<&Rename> {
        self.pending.as_ref().map(|active| &active.sent)
    }

    /// Send the first proposal immediately and retain only the last subsequent edit.
    #[must_use]
    pub fn propose(
        &mut self,
        process: ProcessRef,
        label: Option<String>,
        catalog: &CatalogVersion,
    ) -> Option<Rename> {
        if let Some(active) = &mut self.pending
            && active.sent.epoch() == catalog.epoch
            && active.sent.process() == process
        {
            active.queued = Some(Queued {
                label,
                visible_revision: catalog.revision,
            });
            return None;
        }

        Some(self.start(process, label, catalog.epoch))
    }

    fn start(&mut self, process: ProcessRef, label: Option<String>, epoch: BootId) -> Rename {
        let sent = Rename(Arc::new(Change {
            process,
            epoch,
            label,
        }));
        self.pending = Some(Pending {
            sent: sent.clone(),
            queued: None,
        });
        sent
    }

    /// Apply a catalog name unless a newer receipt is still ahead of the catalog.
    pub fn observe(&mut self, version: &CatalogVersion, label: Option<&str>) -> bool {
        if self
            .ahead
            .as_ref()
            .is_some_and(|commit| commit.epoch == version.epoch && !version.observes(commit))
        {
            return false;
        }

        self.ahead = None;
        if self.saved() == label {
            return false;
        }
        if let Some(active) = &mut self.pending {
            active
                .queued
                .take_if(|next| next.label.as_deref() == active.sent.label());
        }
        self.confirmed = label.map(str::to_owned);
        true
    }

    /// Settle the active request. Ignore replies to superseded requests.
    #[must_use]
    pub fn finish(
        &mut self,
        request: &Rename,
        result: Result<CatalogVersion>,
        catalog: Option<&CatalogVersion>,
    ) -> Option<Completion> {
        let active = self.pending.take_if(|edit| edit.sent.matches(request))?;
        if catalog.is_some_and(|current| current.epoch != request.epoch()) {
            return Some(Completion {
                changed: Err(WorkspaceError::Restarted.into()),
                next: None,
            });
        }

        let saved = result.as_ref().ok().map(|version| version.revision);
        let changed = result.and_then(|version| self.confirm(request, version, catalog));
        let has_host = catalog.is_some() || self.ahead.is_some();
        let next = active
            .queued
            .filter(|_| {
                has_host
                    && !matches!(
                        changed,
                        Err(Error::ReceiptRun | Error::Workspace(WorkspaceError::Restarted))
                    )
            })
            .filter(|next| {
                next.should_send(
                    request.label(),
                    self.saved(),
                    saved.filter(|_| changed.is_ok()),
                )
            })
            .map(|next| self.start(request.process(), next.label, request.epoch()));
        Some(Completion { changed, next })
    }

    fn confirm(
        &mut self,
        request: &Rename,
        version: CatalogVersion,
        catalog: Option<&CatalogVersion>,
    ) -> Result<bool> {
        if version.epoch != request.epoch() {
            return Err(Error::ReceiptRun);
        }
        if self
            .ahead
            .as_ref()
            .is_some_and(|commit| !version.observes(commit))
        {
            return Err(Error::ReceiptRevision);
        }
        if catalog.is_some_and(|current| current.observes(&version)) {
            return Ok(false);
        }

        self.ahead = Some(version);
        let changed = self.saved() != request.label();
        self.confirmed.clone_from(&request.0.label);
        Ok(changed)
    }

    /// Discard work admitted before a host restart.
    pub fn restart(&mut self) -> bool {
        self.ahead = None;
        self.pending.take().is_some()
    }
}

#[cfg(test)]
mod tests;
