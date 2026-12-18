//! Plan per-account edits and reject concurrent changes before replacing a file.

use anyhow::{Context as _, Result, ensure};
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Change {
    Setup,
    Remove,
}

pub(super) struct Edit {
    pub(super) path: PathBuf,
    pub(super) before: Option<String>,
    pub(super) after: Option<String>,
}

pub(super) fn read(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "Expected a regular file at {}",
                path.display()
            );

            Ok(Some(fs::read_to_string(path)?))
        }
    }
}

impl Edit {
    pub(super) fn owned(path: PathBuf, content: String, change: Change) -> Result<Self> {
        let before = read(&path)?;
        ensure!(
            before.as_ref().is_none_or(|text| text == &content),
            "Preserved an existing file at {}",
            path.display()
        );

        Ok(Self {
            path,
            before,
            after: (change == Change::Setup).then_some(content),
        })
    }

    pub(super) fn action(&self) -> &'static str {
        if self.before == self.after {
            "Unchanged"
        } else if self.after.is_some() {
            "Write"
        } else {
            "Remove"
        }
    }

    pub(super) fn apply(self) -> Result<()> {
        if self.before == self.after {
            return Ok(());
        }
        let path = self.path;
        ensure!(
            read(&path)? == self.before,
            "File changed while preparing {}",
            path.display()
        );
        match self.after {
            None => fs::remove_file(&path),
            Some(content) if self.before.is_none() => {
                kade_paths::install_private(&path, content.as_bytes())
            }
            Some(content) => {
                kade_paths::replace_private(&path, |file| file.write_all(content.as_bytes()))
            }
        }
        .with_context(|| format!("Cannot update {}", path.display()))
    }
}
