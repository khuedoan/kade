use super::{SessionEngine, SessionSnapshot};
use kade_protocol::api::activity::{
    MetadataSnapshot, MetadataVersion, TerminalMetadata, TerminalProgress,
};
use kade_protocol::terminal::Activity;
use kade_protocol::{BootId, ProcessRef};
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) type SessionMetadata = HashMap<ProcessRef, Arc<DisplayMetadata>>;

#[derive(Default)]
pub(super) struct MetadataFrame {
    version: Option<MetadataVersion>,
    rows: SessionMetadata,
}

impl MetadataFrame {
    pub(super) fn retain_epoch(&mut self, epoch: BootId) {
        if self.version.is_some_and(|seen| seen.epoch != epoch) {
            *self = Self::default();
        }
    }

    pub(super) fn replace(&mut self, epoch: BootId, frame: MetadataSnapshot) -> bool {
        if frame.version.epoch != epoch
            || self
                .version
                .is_some_and(|seen| !frame.version.follows(seen))
        {
            return false;
        }
        self.version = Some(frame.version);
        self.rows = frame
            .terminals
            .into_iter()
            .map(|row| {
                let old = self
                    .rows
                    .get(&row.address)
                    .filter(|old| old.terminal == row);
                (
                    row.address,
                    old.cloned()
                        .unwrap_or_else(|| Arc::new(DisplayMetadata::new(row))),
                )
            })
            .collect();
        true
    }
}

impl SessionEngine {
    pub(super) fn reconcile_metadata(&mut self, frame: &MetadataFrame) -> bool {
        let Some(live) = &self.live else {
            if self.metadata.is_empty() {
                return false;
            }
            self.metadata = Arc::default();
            return true;
        };
        let snapshot: &SessionSnapshot = &live.snapshot;
        let next: SessionMetadata = snapshot
            .blocks()
            .ids()
            .iter()
            .filter_map(|&block| {
                let process = snapshot.process(block)?;
                Some((process, Arc::clone(frame.rows.get(&process)?)))
            })
            .collect();
        if next.len() != self.metadata.len()
            || next.iter().any(|(id, next)| {
                !self
                    .metadata
                    .get(id)
                    .is_some_and(|old| Arc::ptr_eq(old, next))
            })
        {
            self.metadata = Arc::new(next);
            return true;
        }
        false
    }
}

pub(crate) struct DisplayMetadata {
    pub(crate) terminal: TerminalMetadata,
    pub(crate) progress: Option<(Activity, String)>,
}

impl DisplayMetadata {
    pub(crate) fn new(terminal: TerminalMetadata) -> Self {
        let progress = terminal.progress.map(|progress| {
            let (state, label) = match progress {
                TerminalProgress::Indeterminate | TerminalProgress::Running(_) => {
                    (Activity::Working, "Working")
                }
                TerminalProgress::Paused(_) => (Activity::Blocked, "Paused"),
                TerminalProgress::Failed(_) => (Activity::Error, "Failed"),
            };
            let detail = progress.percent().map_or_else(
                || label.to_owned(),
                |percent| format!("{label} · {percent}%"),
            );
            (state, detail)
        });
        Self { terminal, progress }
    }
}
