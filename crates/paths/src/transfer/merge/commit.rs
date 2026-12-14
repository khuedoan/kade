use super::file::FileUnlinks;
use super::unix::{entry, identity, publish};
use super::{
    Addition, DestinationAccess, Directory, FileState, ItemChange, Prepared, Rename, Replacement,
    TreeChange, TreeEntry, conflict, open_child,
};
use crate::transfer::EntryError;
use std::ffi::OsStr;
use std::io;
use std::ops::AddAssign;
use std::path::{Path, PathBuf};

impl Prepared {
    /// Publish a single item. Use [`BatchCommit::publish`] for multiple items.
    ///
    /// # Errors
    /// Returns the failure and the number of entries already moved into place.
    pub fn commit(self) -> Result<PublishedEntries, CommitError> {
        let mut batch = BatchCommit::default();
        batch.publish(self)?;
        Ok(batch.published())
    }
}

/// Publication state for one checked batch. A later item can refer to an inode
/// that lost a different name in an earlier item.
#[derive(Default)]
pub struct BatchCommit {
    published: PublishedEntries,
    unlinks: FileUnlinks,
}

impl BatchCommit {
    /// Return the number of published entries across all items so far.
    #[must_use]
    pub const fn published(&self) -> PublishedEntries {
        self.published
    }

    /// Publish the next prepared item in this batch.
    ///
    /// # Errors
    /// Returns the failed entry and the total already moved, including earlier items.
    pub fn publish(&mut self, item: Prepared) -> Result<(), CommitError> {
        let source = &item.source;
        let failed = |error| CommitError::at(self.published, PathBuf::new(), error);
        match item.change {
            ItemChange::Keep => return Ok(()),
            ItemChange::Create(entry) => {
                let rename = Rename::Create {
                    published: &mut self.published,
                    directory: match (&entry, item.directory_mode) {
                        (TreeEntry::Directory(directory), Some(mode)) => Some((mode, directory)),
                        _ => None,
                    },
                };
                publish(
                    item.stage.directory(),
                    source,
                    &item.target,
                    &item.name,
                    rename,
                )
                .map_err(|error| CommitError::at(self.published, PathBuf::new(), error))?;
            }
            ItemChange::Replace(expected) => {
                item.access
                    .check_replace_parent(&item.target)
                    .map_err(failed)?;
                self.replace_file(&item.target, &item.name, expected, item.access, || {
                    publish(
                        item.stage.directory(),
                        source,
                        &item.target,
                        &item.name,
                        Rename::Replace,
                    )
                })
                .map_err(|error| CommitError::at(self.published, PathBuf::new(), error))?;
            }
            ItemChange::Merge(plan) => {
                let TreeEntry::Directory(saved) =
                    entry(&item.target, &item.name).map_err(failed)?
                else {
                    return Err(failed(conflict()));
                };
                if identity(&saved).map_err(failed)? != plan.expected {
                    return Err(failed(conflict()));
                }
                plan.dangling
                    .check_merge(&plan.destination, &|| false)
                    .map_err(failed)?;
                self.publish_changes(
                    &plan.source,
                    &plan.destination,
                    plan.changes,
                    item.access,
                    Path::new(""),
                )?;
            }
        }
        Ok(())
    }

    fn publish_changes(
        &mut self,
        source: &Directory,
        destination: &Directory,
        changes: Vec<TreeChange>,
        access: DestinationAccess,
        parent: &Path,
    ) -> Result<(), CommitError> {
        access
            .check(destination)
            .map_err(|error| CommitError::at(self.published, parent.to_owned(), error))?;

        for change in changes {
            let failed =
                |name: &OsStr, error| CommitError::at(self.published, parent.join(name), error);
            match change {
                TreeChange::Add(addition) => {
                    let path = parent.join(&addition.name);
                    addition
                        .commit(source, destination, &mut self.published)
                        .map_err(|error| CommitError::at(self.published, path, error))?;
                }
                TreeChange::Replace(name, Replacement::File(expected)) => {
                    self.replace_file(destination, &name, expected, access, || {
                        publish(source, &name, destination, &name, Rename::Replace)
                    })
                    .map_err(|error| CommitError::at(self.published, parent.join(name), error))?;
                }
                TreeChange::Replace(name, Replacement::Link(expected)) => {
                    let failed = |error| failed(&name, error);
                    expected.check(destination, &name).map_err(failed)?;
                    publish(source, &name, destination, &name, Rename::Replace).map_err(failed)?;
                    self.published += PublishedEntries(1);
                }
                TreeChange::InDirectory(name, expected, children) => {
                    let failed = |error| failed(&name, error);
                    let (TreeEntry::Directory(from), TreeEntry::Directory(to)) = (
                        entry(source, &name).map_err(failed)?,
                        entry(destination, &name).map_err(failed)?,
                    ) else {
                        return Err(failed(conflict()));
                    };
                    if identity(&to).map_err(failed)? != expected {
                        return Err(failed(conflict()));
                    }
                    self.publish_changes(&from, &to, children, access, &parent.join(name))?;
                }
                TreeChange::SetDirectoryMode(mode) => {
                    mode.apply(destination, access).map_err(|error| {
                        CommitError::at(self.published, parent.to_owned(), error)
                    })?;
                }
            }
        }
        Ok(())
    }

    fn replace_file(
        &mut self,
        directory: &Directory,
        name: &OsStr,
        expected: FileState,
        access: DestinationAccess,
        replace: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let before = self.unlinks.expected(expected);
        let file = before.check(directory, name, access)?;

        replace()?;
        self.published += PublishedEntries(1);
        self.unlinks.record(&file, expected, before);
        Ok(())
    }
}

impl Addition {
    fn commit(
        self,
        source: &Directory,
        destination: &Directory,
        published: &mut PublishedEntries,
    ) -> io::Result<()> {
        let directory = self
            .mode
            .map(|mode| open_child(source, &self.name).map(|directory| (mode, directory)))
            .transpose()?;
        let rename = Rename::Create {
            published,
            directory: directory.as_ref().map(|(mode, dir)| (*mode, dir)),
        };
        publish(source, &self.name, destination, &self.name, rename)
    }
}

/// Number of published entries, including whole subtrees moved as one entry.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedEntries(pub(super) u32);

impl PublishedEntries {
    /// Return the number of entries moved into place.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl AddAssign for PublishedEntries {
    fn add_assign(&mut self, other: Self) {
        self.0 += other.0;
    }
}

/// A checked change failed during publication.
#[derive(Debug, thiserror::Error)]
#[error("Cannot publish a checked copy change")]
pub struct CommitError {
    published: PublishedEntries,
    entry: PathBuf,
    #[source]
    cause: io::Error,
}

impl CommitError {
    fn at(published: PublishedEntries, mut entry: PathBuf, cause: io::Error) -> Self {
        match cause.downcast::<EntryError>() {
            Ok(EntryError { path, cause }) => {
                entry.push(path);
                Self::at(published, entry, cause)
            }
            Err(cause) => Self {
                published,
                entry,
                cause,
            },
        }
    }

    /// Return the count, relative entry path and cause of the failure.
    /// The path is empty when the failure concerns the destination itself.
    #[must_use]
    pub fn into_parts(self) -> (PublishedEntries, PathBuf, io::Error) {
        (self.published, self.entry, self.cause)
    }
}
