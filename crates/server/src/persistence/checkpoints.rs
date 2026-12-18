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

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::io;

    fn shells(cwd: &str) -> Vec<TrackedShell> {
        if cwd == "empty" {
            return Vec::new();
        }

        vec![TrackedShell {
            session: Weak::new(),
            cwd: Some(cwd.into()),
        }]
    }

    #[test]
    fn lean_directory_changes() -> Result<()> {
        let traces = include_str!("../../tests/fixtures/directories.tsv");
        assert_eq!(traces.lines().count(), 36);

        for trace in traces.lines() {
            let fields: Vec<_> = trace.split('\t').collect();
            let [order, cwd, saved, layout, attempted, success] = fields[..] else {
                panic!("Invalid directory trace {trace}");
            };

            let checkpoints = DirectoryCheckpoints::default();
            checkpoints.replace(shells("old"), || Ok(()))?;

            let mut writes = 0;
            let result = checkpoints.refresh(
                |_| {
                    for name in order.split(',').filter(|name| *name != "-") {
                        let result = checkpoints.replace(shells(name), || {
                            if name == "fail" {
                                return Err(io::Error::other("Layout write failed").into());
                            }
                            Ok(())
                        });
                        assert_eq!(result.is_err(), name == "fail", "{trace}");
                    }

                    (cwd != "missing").then(|| cwd.into())
                },
                |changes| {
                    writes += 1;
                    assert_eq!(changes, [(0, PathBuf::from("new"))], "{trace}");
                    if saved != "true" {
                        return Err(io::Error::other("Directory write failed").into());
                    }
                    Ok(())
                },
            );

            assert_eq!(result.is_ok(), success.parse::<bool>()?, "{trace}");
            assert_eq!(writes, usize::from(attempted.parse::<bool>()?), "{trace}");

            let current = checkpoints
                .0
                .into_inner()
                .expect("directory checkpoint mutex")
                .expect("Shell order after scan");
            assert_eq!(current.len(), usize::from(layout != "empty"), "{trace}");
            if let Some(shell) = current.first() {
                assert_eq!(shell.cwd, Some(layout.into()), "{trace}");
            }
        }

        Ok(())
    }
}
