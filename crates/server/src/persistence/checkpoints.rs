//! Each directory scan borrows the shell order from the last saved layout.
//! A successful layout write invalidates any scan in progress.

use crate::blocks::terminal::TerminalProcess;
use crate::persistence::{Result, Store, WorkspaceRecord, try_lock};
use std::path::PathBuf;
use std::sync::{Mutex, Weak};

struct TrackedShell {
    session: Weak<TerminalProcess>,
    cwd: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct DirectoryCheckpoints(Mutex<Option<Vec<TrackedShell>>>);

impl DirectoryCheckpoints {
    pub(crate) fn try_finish(&self, store: &Store, record: &WorkspaceRecord) -> Result<()> {
        let mut tracked = try_lock(&self.0)?;
        store.try_save_workspace(record)?;
        let old = tracked.replace(Vec::new());
        drop(tracked);
        drop(old);
        Ok(())
    }

    pub(crate) fn save_workspace(
        &self,
        store: &Store,
        record: &WorkspaceRecord,
        shells: impl Iterator<Item = (Weak<TerminalProcess>, Option<PathBuf>)>,
    ) -> Result<()> {
        let shells = shells
            .map(|(session, cwd)| TrackedShell { session, cwd })
            .collect();
        self.replace(shells, || store.save_workspace(record))
    }

    fn replace(&self, shells: Vec<TrackedShell>, save: impl FnOnce() -> Result<()>) -> Result<()> {
        let mut tracked = self.0.lock().expect("directory checkpoint mutex");
        save()?;
        let old = tracked.replace(shells);
        drop(tracked);
        drop(old);
        Ok(())
    }

    pub(crate) fn refresh(
        &self,
        mut directory: impl FnMut(&Weak<TerminalProcess>) -> Option<PathBuf>,
        save: impl FnOnce(&[(usize, PathBuf)]) -> Result<()>,
    ) -> Result<()> {
        let Some(shells) = self.0.lock().expect("directory checkpoint mutex").take() else {
            return Ok(());
        };

        let mut changes = Vec::new();
        for (index, shell) in shells.iter().enumerate() {
            if let Some(cwd) = directory(&shell.session)
                && shell.cwd.as_ref() != Some(&cwd)
            {
                changes.push((index, cwd));
            }
        }

        let mut tracked = self.0.lock().expect("directory checkpoint mutex");

        if tracked.is_some() {
            return Ok(());
        }

        let shells = tracked.insert(shells);
        if !changes.is_empty() {
            save(&changes)?;

            for (index, cwd) in changes {
                shells[index].cwd = Some(cwd);
            }
        }

        drop(tracked);
        Ok(())
    }
}
