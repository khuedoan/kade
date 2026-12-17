//! Merge the last directory from the home host with pending local edits.

use super::{HostKey, SavedHost, read_home, save_file};
use crate::connection::shared::validate_entry;
use crate::{Error, Result};
use kade_protocol::shared::{HostEdit, HostEntry, MAX_MESSAGE_BYTES};
use kade_transport::iroh::address;
use std::path::Path;
use std::sync::Arc;

const MAX_DIRECTORY_BYTES: usize = MAX_MESSAGE_BYTES * 2;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Directory {
    entries: Vec<HostEntry>,
    pub(super) edits: Vec<HostEdit>,
}

impl Directory {
    pub(super) fn read(dir: &Path, home: &str) -> Result<Self> {
        let id = address::public_id(home)?;
        let path = dir.join(format!("shared-{id}.json"));
        let Some(data) = kade_paths::read_private(&path, MAX_DIRECTORY_BYTES as u64)? else {
            return Ok(Self::default());
        };
        Ok(serde_json::from_slice(&data)?)
    }

    pub(super) fn current(dir: &Path, home: &str) -> Result<Self> {
        if read_home(dir)?.as_deref() != Some(home) {
            return Err(Error::HomeChanged);
        }
        Self::read(dir, home)
    }

    pub(super) fn update(dir: &Path, home: &str, change: impl FnOnce(&mut Self)) -> Result<()> {
        let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
        let mut saved = Self::current(dir, home)?;
        change(&mut saved);
        saved.save(dir, home)
    }

    pub(super) fn save(&self, dir: &Path, home: &str) -> Result<()> {
        let id = address::public_id(home)?;
        let data = serde_json::to_vec(self)?;
        if data.len() > MAX_DIRECTORY_BYTES {
            return Err(Error::SharedLimit);
        }
        save_file(dir, &format!("shared-{id}.json"), &data)
    }

    pub(super) fn confirm(&mut self, entries: Vec<HostEntry>, applied: &[HostEdit]) {
        self.entries = entries;
        self.edits.retain(|edit| !applied.contains(edit));
    }

    pub(super) fn queue(&mut self, edit: HostEdit) {
        self.edits.retain(|old| old.id() != edit.id());
        self.edits.push(edit);
    }

    pub(super) fn resolved(self, home: &str) -> Vec<SavedHost> {
        let Self { mut entries, edits } = self;

        for edit in edits {
            edit.apply(&mut entries);
        }

        let home = Arc::<str>::from(home);
        entries
            .into_iter()
            .filter_map(|entry| {
                let id = validate_entry(&entry).ok()?;
                Some(SavedHost {
                    key: HostKey {
                        id,
                        home: Some(Arc::clone(&home)),
                    },
                    label: entry.name,
                    route: entry.route,
                    explicit_label: true,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirming_an_older_edit_preserves_a_newer_name() {
        let entry = HostEntry {
            id: "5866666666666666666666666666666666666666666666666666666666666666".into(),
            name: "First".into(),
            route: None,
        };
        let sent = HostEdit::Save(entry.clone());
        let mut directory = Directory::default();
        directory.queue(sent.clone());
        directory.queue(HostEdit::Save(HostEntry {
            name: "Second".into(),
            ..entry.clone()
        }));
        directory.confirm(vec![entry], &[sent]);
        assert_eq!(directory.edits.len(), 1);
        let hosts = directory.resolved("home");
        assert_eq!(hosts[0].label, "Second");
        assert!(hosts[0].key.is_shared());
    }

    #[test]
    fn cached_hosts_reject_invalid_addresses_in_entries_and_edits() {
        let entry = HostEntry {
            id: "a".into(),
            name: "Build".into(),
            route: Some("kadepair1.invalid".into()),
        };
        let directory = Directory {
            entries: vec![entry.clone()],
            edits: vec![HostEdit::Save(HostEntry {
                id: "b".into(),
                ..entry
            })],
        };
        assert!(directory.resolved("home").is_empty());
    }

    #[test]
    fn a_late_refresh_cannot_restore_a_forgotten_host() {
        let entry = HostEntry {
            id: "5866666666666666666666666666666666666666666666666666666666666666".into(),
            name: "Build".into(),
            route: None,
        };
        let mut directory = Directory::default();
        let sent = HostEdit::Save(entry.clone());
        directory.queue(sent.clone());
        directory.queue(HostEdit::Forget {
            id: entry.id.clone(),
        });
        directory.confirm(vec![entry], &[sent]);
        assert!(directory.resolved("home").is_empty());
    }
}
