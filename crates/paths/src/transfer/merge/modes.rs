use super::file::file_mode;
use super::{
    Addition, Comparison, DestinationAccess, Directory, ItemChange, TreeChange, TreeEntry,
    conflict, open_child,
};
use crate::transfer::metadata::{DirectoryModes, UnixMode};
use crate::transfer::{check_active, tree_names};
use std::io;
use std::path::Path;

impl DirectoryModes {
    pub(super) fn requested(&self, path: &Path, access: DestinationAccess) -> Option<UnixMode> {
        if access.preserves_directory_modes() {
            self.at(path)
        } else {
            None
        }
    }

    pub(super) fn finish_added(
        &self,
        change: &ItemChange,
        access: DestinationAccess,
        canceled: &dyn Fn() -> bool,
    ) -> io::Result<Option<UnixMode>> {
        let root = Path::new("");
        let Some(mode) = self.requested(root, access) else {
            return Ok(None);
        };

        match change {
            ItemChange::Create(TreeEntry::Directory(directory)) => {
                self.finish_descendants(directory, root, canceled)?;
                Ok(Some(mode))
            }
            ItemChange::Merge(plan) => {
                self.finish_additions(&plan.changes, &plan.source, root, canceled)?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn finish_additions(
        &self,
        changes: &[TreeChange],
        source: &Directory,
        path: &Path,
        canceled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        for change in changes {
            check_active(canceled)?;
            match change {
                TreeChange::Add(Addition {
                    name,
                    mode: Some(_),
                }) => {
                    let child = open_child(source, name)?;
                    self.finish_descendants(&child, &path.join(name), canceled)?;
                }
                TreeChange::InDirectory(name, _, changes) => {
                    let child = open_child(source, name)?;
                    self.finish_additions(changes, &child, &path.join(name), canceled)?;
                }
                TreeChange::Add(_) | TreeChange::Replace(..) | TreeChange::SetDirectoryMode(_) => {}
            }
        }
        Ok(())
    }

    // Moving a directory between parents can require write access to the directory.
    fn finish_descendants(
        &self,
        directory: &Directory,
        path: &Path,
        canceled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        for name in tree_names(directory)? {
            check_active(canceled)?;
            let name = name?;
            let child = path.join(&name);
            if let Some(mode) = self.at(&child) {
                let directory = open_child(directory, &name)?;
                self.finish_descendants(&directory, &child, canceled)?;
                mode.apply(&directory)?;
            }
        }
        check_active(canceled)
    }
}

pub(super) struct DirectoryModeChange {
    expected: u32,
    requested: UnixMode,
}

impl Comparison<'_> {
    pub(super) fn directory_mode_change(
        &self,
        destination: &Directory,
        path: &Path,
    ) -> io::Result<Option<DirectoryModeChange>> {
        if !self.refresh {
            return Ok(None);
        }
        let Some(requested) = self.modes.directories.requested(path, self.access) else {
            return Ok(None);
        };
        let expected = file_mode(&destination.metadata()?);
        Ok(
            (expected != requested.bits()).then_some(DirectoryModeChange {
                expected,
                requested,
            }),
        )
    }
}

impl DirectoryModeChange {
    pub(super) fn apply(
        self,
        destination: &Directory,
        access: DestinationAccess,
    ) -> io::Result<()> {
        access.check(destination)?;
        if file_mode(&destination.metadata()?) != self.expected {
            return Err(conflict());
        }
        self.requested.apply(destination)
    }
}
