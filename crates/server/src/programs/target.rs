//! Keep the selected absolute command name (including aliases such as /bin/sh)
//! and verify its target before passing it to the PTY.

use super::{Error, Result};
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct FileId {
    device: u64,
    inode: u64,
}

impl FileId {
    fn from_metadata(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
        }
    }

    fn matches(&self, path: &Path) -> bool {
        path.metadata()
            .is_ok_and(|meta| *self == Self::from_metadata(&meta))
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Transcript {
    pub(super) path: PathBuf,
    id: FileId,
    created: SystemTime,
}

impl Transcript {
    pub(super) fn read(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::Absolute("transcript"));
        }
        let metadata = path.metadata()?;
        if !metadata.is_file() {
            return Err(Error::Transcript);
        }

        Ok(Self {
            path: path.to_owned(),
            id: FileId::from_metadata(&metadata),
            created: metadata.created()?,
        })
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Directory {
    pub path: PathBuf,
    id: FileId,
    // The filesystem can reuse the inode as soon as a directory is removed.
    created: SystemTime,
}

impl Directory {
    pub(super) fn read(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::Absolute("restart directory"));
        }
        let path = fs::canonicalize(path)?;
        let meta = path.metadata()?;
        if !meta.is_dir() || path.to_str().is_none() {
            return Err(Error::Directory);
        }

        Ok(Self {
            path,
            id: FileId::from_metadata(&meta),
            created: meta.created().map_err(Error::Created)?,
        })
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Executable {
    pub path: PathBuf,
    pub image: PathBuf,
    id: FileId,
    changed: (i64, i64),
}

impl Executable {
    pub(super) fn read(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::Absolute("executable"));
        }

        let image = fs::canonicalize(path)
            .map_err(|source| Error::Canonicalize(path.to_owned(), source))?;
        let meta = image.metadata()?;
        if !meta.is_file() || meta.mode() & 0o111 == 0 || image.to_str().is_none() {
            return Err(Error::Executable(image));
        }

        Ok(Self {
            path: path.to_owned(),
            image,
            id: FileId::from_metadata(&meta),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    pub(super) fn matches(&self, image: &Path) -> bool {
        self.image == image && self.id.matches(image)
    }

    pub(super) fn command(&self, arguments: &[String], cwd: &Directory) -> Result<CommandBuilder> {
        if Self::read(&self.path).ok().as_ref() != Some(self) {
            return Err(Error::ExecutableChanged);
        }
        if Directory::read(&cwd.path).ok().as_ref() != Some(cwd) {
            return Err(Error::DirectoryChanged);
        }

        let mut command = CommandBuilder::new(&self.path);
        command.args(arguments);
        command.cwd(&cwd.path);
        Ok(command)
    }
}
