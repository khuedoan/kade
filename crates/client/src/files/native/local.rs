use super::{Error, Result};
use kade_paths::transfer::merge::{
    self, DestinationAccess, Directory, Prepared, Publication, Stage, Staged,
};
use kade_protocol::filesystem::{CopyBudget, WriteMode};
use std::ffi::{OsStr, OsString};
use std::io;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) struct Root {
    path: PathBuf,
    directory: Arc<Directory>,
    access: DestinationAccess,
}

impl Root {
    pub(super) fn open(path: &Path, access: DestinationAccess) -> Result<Self> {
        let path = path.parent().ok_or(Error::Destination)?.to_owned();
        let directory = Arc::new(open_directory(&path)?);
        Ok(Self {
            path,
            directory,
            access,
        })
    }

    pub(super) fn name(&self, path: &Path) -> Result<OsString> {
        let parent = path.parent().ok_or(Error::Destination)?;
        let name = path.file_name().ok_or(Error::Destination)?;
        if self.path != parent && !merge::same_directory(&self.directory, &open_directory(parent)?)?
        {
            return Err(Error::BatchDestination);
        }
        if name
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with(".kade-copy-")
        {
            return Err(Error::Destination);
        }
        Ok(name.to_owned())
    }

    pub(super) fn check(&self) -> Result<()> {
        if !merge::same_directory(&self.directory, &open_directory(&self.path)?)? {
            return Err(Error::Destination);
        }
        Ok(())
    }

    pub(super) fn stage(&self) -> io::Result<Stage> {
        Stage::create(&self.directory, ".kade-copy-")
    }

    pub(super) fn check_targets<'a>(
        &self,
        names: impl Iterator<Item = &'a OsStr>,
        mode: WriteMode,
        budget: CopyBudget,
    ) -> Result<()> {
        self.check()?;
        let reserved = self.stage()?;
        for name in names {
            reserved.reserve(name).map_err(|error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    Error::Duplicate
                } else {
                    error.into()
                }
            })?;
            if mode == WriteMode::New && merge::existing(&self.directory, name)?.is_some() {
                return Err(Error::Exists);
            }
        }
        merge::check_space(&self.directory, budget.reserved_bytes())?;
        Ok(())
    }

    pub(super) fn prepare(
        &self,
        staged: Staged,
        name: OsString,
        mode: WriteMode,
        canceled: impl Fn() -> bool,
    ) -> Result<Prepared> {
        let publication = match mode {
            WriteMode::New => Publication::Create,
            WriteMode::ReplaceFile => Publication::ReplaceFile,
            WriteMode::Reconcile => Publication::Reconcile,
            WriteMode::Refresh => Publication::Refresh,
        };
        staged
            .prepare(
                Arc::clone(&self.directory),
                name,
                publication,
                self.access,
                canceled,
            )
            .map_err(|error| {
                if mode == WriteMode::New && error.kind() == ErrorKind::AlreadyExists {
                    Error::Exists
                } else {
                    error.into()
                }
            })
    }
}

use kade_paths::transfer::open_copy_directory as open_directory;
