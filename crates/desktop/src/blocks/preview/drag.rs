use super::{FileView, content};
use anyhow::Result;
use gpui::prelude::*;
use gpui::{Context, Div, ExternalDragPayload, FileDragPaths, Stateful};
use kade_client::connection::Client;
use kade_protocol::filesystem::CopyName;
use std::env;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

#[derive(Clone)]
pub(crate) struct RemoteFile {
    pub(super) client: Arc<Client>,
    pub(super) path: Arc<str>,
    pub(super) directory: bool,
}

impl RemoteFile {
    pub(super) fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }
}

pub(super) fn private_copy(name: &str) -> Result<(TempDir, PathBuf)> {
    let name = CopyName::parse(name)?.as_str();
    let scratch = kade_paths::private_tempdir_in(&env::temp_dir(), "kade-drag-")?;
    let path = scratch.path().join(name);
    Ok((scratch, path))
}

#[derive(Clone)]
pub(crate) enum FileDrag {
    Preview(Arc<str>, Arc<Vec<u8>>),
    Remote(RemoteFile, Option<Arc<Vec<u8>>>),
    Saved { path: Arc<Path>, directory: bool },
}

impl FileDrag {
    fn name(&self) -> &str {
        match self {
            Self::Remote(source, _) => source.name(),
            Self::Preview(path, _) => path.rsplit('/').next().unwrap_or_default(),
            Self::Saved { path, .. } => path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default(),
        }
    }

    pub(super) fn prepare(&self) -> Result<(FileDragPaths, Option<TempDir>)> {
        match self {
            Self::Saved { path, directory } => {
                Ok((FileDragPaths::new([(path.to_path_buf(), *directory)]), None))
            }
            Self::Remote(_, None) => {
                anyhow::bail!("Save this item before dragging it outside Kade")
            }
            Self::Preview(_, bytes) | Self::Remote(_, Some(bytes)) => {
                let (scratch, path) = private_copy(self.name())?;
                kade_paths::create_private(&path)?.write_all(bytes)?;
                Ok((FileDragPaths::new([(path, false)]), Some(scratch)))
            }
        }
    }
}
