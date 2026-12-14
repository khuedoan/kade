use super::file::file_mode;
use super::unix::{entry, identity};
use super::{
    Addition, Comparison, DestinationAccess, Directory, FileState, ItemChange, MergePlan, Prepared,
    Publication, Replacement, Staged, TreeChange, TreeEntry, conflict, existing,
};
#[cfg(target_os = "macos")]
use crate::transfer::darwin;
use crate::transfer::{CopyIssue, DanglingLinks, at_entry, check_active, tree_names as names};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;

impl Staged {
    /// Check the destination and prepare every change for this item.
    ///
    /// # Errors
    /// Fails on conflicts, filesystem or access errors, or cancellation.
    pub fn prepare(
        self,
        target: Arc<Directory>,
        name: OsString,
        publication: Publication,
        access: DestinationAccess,
        canceled: impl Fn() -> bool,
    ) -> io::Result<Prepared> {
        let incoming = self.entry;
        if matches!(publication, Publication::ReplaceFile)
            && !matches!(incoming, TreeEntry::File(_))
        {
            return Err(replace_error());
        }

        let change = match (existing(&target, &name)?, publication) {
            (None, _) => ItemChange::Create(incoming),
            (Some(_), Publication::Create) => return Err(conflict()),
            (Some(_), Publication::ReplaceFile) => {
                let (TreeEntry::File(file), TreeEntry::File(saved)) =
                    (incoming, entry(&target, &name)?)
                else {
                    return Err(replace_error());
                };
                access.check_replace_parent(&target)?;
                let state = FileState::replaceable(&saved, access)?.ok_or_else(replace_error)?;
                let mode = state.replacement_mode(
                    file_mode(&file.metadata()?),
                    self.modes.preserves_mode(),
                    access,
                );
                state.prepare_replacement(&file, mode)?;
                ItemChange::Replace(state)
            }
            (Some(_), Publication::Reconcile | Publication::Refresh) => {
                let comparison = Comparison {
                    refresh: matches!(publication, Publication::Refresh),
                    modes: &self.modes,
                    access,
                    canceled: &canceled,
                };
                comparison.reconcile(incoming, &target, &name, self.dangling)?
            }
        };

        #[cfg(target_os = "macos")]
        if matches!(change, ItemChange::Create(_) | ItemChange::Replace(_)) {
            darwin::check_companion(&target, &name)?;
        }
        self.modes
            .apply(self.stage.directory(), Path::new(&self.name), &canceled)?;

        Ok(Prepared {
            directory_mode: self
                .modes
                .directories
                .finish_added(&change, access, &canceled)?,
            change,
            source: self.name,
            stage: self.stage,
            target,
            name,
            access,
        })
    }
}

impl Comparison<'_> {
    fn reconcile(
        &self,
        incoming: TreeEntry,
        target: &Directory,
        name: &OsStr,
        dangling: DanglingLinks,
    ) -> io::Result<ItemChange> {
        match (incoming, entry(target, name)?) {
            (TreeEntry::File(file), TreeEntry::File(saved)) => {
                if let Some(state) = self.file_replacement(&file, &saved, Path::new(""))? {
                    self.access.check_replace_parent(target)?;
                    Ok(ItemChange::Replace(state))
                } else {
                    Ok(ItemChange::Keep)
                }
            }
            (TreeEntry::Directory(source), TreeEntry::Directory(destination)) => {
                let expected = identity(&destination)?;
                let changes = self.inspect(&source, &destination, Path::new(""))?;
                dangling.check_merge(&destination, self.canceled)?;
                Ok(ItemChange::Merge(MergePlan {
                    source,
                    destination,
                    expected,
                    changes,
                    dangling,
                }))
            }
            _ => Err(conflict()),
        }
    }

    fn inspect(
        &self,
        source: &Directory,
        destination: &Directory,
        parent: &Path,
    ) -> io::Result<Vec<TreeChange>> {
        let at_parent = |error| at_entry(parent, error);
        self.access.check(destination).map_err(at_parent)?;

        let mut changes = Vec::new();
        for name in names(source).map_err(at_parent)? {
            check_active(self.canceled)?;
            let name = name.map_err(at_parent)?;
            if name == "." || name == ".." {
                continue;
            }

            let path = parent.join(&name);
            let at_child = |error| at_entry(&path, error);
            let saved = match entry(destination, &name) {
                Ok(saved) => saved,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    #[cfg(target_os = "macos")]
                    darwin::check_companion(destination, &name).map_err(at_child)?;
                    changes.push(TreeChange::Add(Addition {
                        name,
                        mode: self.modes.directories.requested(&path, self.access),
                    }));
                    continue;
                }
                Err(error) => return Err(at_child(error)),
            };

            let incoming = entry(source, &name).map_err(at_child)?;
            match (incoming, saved) {
                (TreeEntry::File(incoming), TreeEntry::File(saved)) => {
                    if let Some(state) = self
                        .file_replacement(&incoming, &saved, &path)
                        .map_err(at_child)?
                    {
                        #[cfg(target_os = "macos")]
                        darwin::check_companion(destination, &name).map_err(at_child)?;
                        changes.push(TreeChange::Replace(name, Replacement::File(state)));
                    }
                }
                (TreeEntry::Directory(incoming), TreeEntry::Directory(saved)) => {
                    let children = self.inspect(&incoming, &saved, &path)?;
                    if !children.is_empty() {
                        let expected = identity(&saved).map_err(at_child)?;
                        changes.push(TreeChange::InDirectory(name, expected, children));
                    }
                }
                (incoming, saved) => {
                    if let Some(replacement) =
                        self.link_replacement(incoming, saved).map_err(at_child)?
                    {
                        changes.push(TreeChange::Replace(name, replacement));
                    }
                }
            }
        }

        if let Some(mode) = self
            .directory_mode_change(destination, parent)
            .map_err(at_parent)?
        {
            changes.push(TreeChange::SetDirectoryMode(mode));
        }
        Ok(changes)
    }

    fn link_replacement(
        &self,
        incoming: TreeEntry,
        saved: TreeEntry,
    ) -> io::Result<Option<Replacement>> {
        match (incoming, saved) {
            (TreeEntry::Link(incoming), TreeEntry::Link(saved)) if incoming.has_target(&saved) => {
                Ok(None)
            }
            (TreeEntry::Link(_), TreeEntry::Link(_)) if !self.refresh => Err(io::Error::new(
                ErrorKind::AlreadyExists,
                CopyIssue::DifferentMember,
            )),
            _ if !self.refresh => Err(conflict()),
            (TreeEntry::Link(_), TreeEntry::Link(saved)) => Ok(Some(Replacement::Link(saved))),
            _ if matches!(self.access, DestinationAccess::Private) => Err(conflict()),
            (TreeEntry::Link(_), TreeEntry::File(saved)) => {
                let state = FileState::replaceable(&saved, self.access)?.ok_or_else(conflict)?;
                Ok(Some(Replacement::File(state)))
            }
            (TreeEntry::File(_), TreeEntry::Link(saved)) => Ok(Some(Replacement::Link(saved))),
            _ => Err(conflict()),
        }
    }
}

fn replace_error() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidInput,
        "Replacement requires a regular file",
    )
}
