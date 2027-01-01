use super::{FileAction, FileView, content};
use crate::actions::{Command, Page};
use crate::tabs::drag::DragLabel;
use crate::theme::Ui;
use crate::window::{Desktop, update_if_alive};
use anyhow::Result;
use gpui::prelude::*;
use gpui::{Context, Div, ExternalDragPayload, FileDragPaths, Stateful};
use kade_client::connection::Client;
use kade_preview::navigation::Selection;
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
    pub(super) fn selected(
        app: &Desktop,
        selected: &Selection<FileView>,
        cx: &Context<Desktop>,
    ) -> Option<Self> {
        let path = Arc::clone(selected.path());
        let bytes = selected.view.read(cx).bytes().cloned();
        if let Some(client) = app.workspace.host().remote_client() {
            return Some(Self::Remote(
                RemoteFile {
                    client: Arc::clone(client),
                    path,
                    directory: false,
                },
                bytes,
            ));
        }
        Some(Self::Preview(path, bytes?))
    }

    pub(crate) fn picked(app: &Desktop, command: &Command, cx: &Context<Desktop>) -> Option<Self> {
        if let Command::FilePaneAction(id, view, FileAction::Save) = command {
            let selected = app.workspace.file_block(*id)?.selected();
            return (selected.view.id() == *view)
                .then(|| Self::selected(app, selected, cx))
                .flatten();
        }
        let palette = app.overlay.palette.as_ref()?;
        let Page::Directory {
            listing: Some(listing),
            ..
        } = &palette.page
        else {
            return None;
        };
        if !app.workspace.view().native_io() || palette.busy() {
            return None;
        }
        let (path, directory) = match command {
            Command::BrowseDirectory(_, path) => (path, true),
            Command::PastePath(_, path) => (path, listing.path == *path),
            _ => return None,
        };
        if !app.workspace.host().absolute_path(path) || Path::new(path).file_name().is_none() {
            return None;
        }
        Some(app.workspace.host().remote_client().map_or_else(
            || Self::Saved {
                path: Path::new(path).into(),
                directory,
            },
            |client| {
                Self::Remote(
                    RemoteFile {
                        client: Arc::clone(client),
                        path: path.as_str().into(),
                        directory,
                    },
                    None,
                )
            },
        ))
    }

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

    pub(crate) fn attach(
        self,
        element: Stateful<Div>,
        ui: Ui,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let desktop = cx.weak_entity();
        let owner = desktop.clone();
        element
            .on_drag(self, move |file, _, _, cx| {
                update_if_alive(&owner, cx, |app, cx| {
                    if app.overlay.palette.is_some() {
                        app.overlay
                            .dismiss_palette(&mut app.workspace, &mut app.input);
                        cx.notify();
                    }
                });
                cx.new(|_| DragLabel(file.name().to_owned().into(), ui))
            })
            .external_drag_payload(move |file: &Self, window, cx| {
                let fail = |error, cx: &mut gpui::App| {
                    update_if_alive(&desktop, cx, |app, cx| {
                        app.feedback.show(format!("Cannot drag file. {error}"), cx);
                    });
                };
                #[cfg(target_os = "macos")]
                if let Self::Remote(source, None) = file {
                    if let Err(error) = super::finder::promise(source, desktop.clone(), window, cx)
                    {
                        fail(error, cx);
                    }
                    cx.stop_active_drag(window);
                    return None;
                }
                match file.prepare() {
                    Ok((paths, scratch)) => {
                        if let Some(scratch) = scratch {
                            content::keep_until_quit(scratch, cx);
                        }
                        Some(ExternalDragPayload::Files(paths))
                    }
                    Err(error) => {
                        cx.stop_active_drag(window);
                        fail(error, cx);
                        None
                    }
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, FileDrag, Result};
    use std::fs;

    #[test]
    fn drag_exports_only_the_previewed_bytes_under_a_private_name() -> Result<()> {
        let file = FileDrag::Preview("/remote/folder/note.md".into(), Arc::new(b"hello".to_vec()));
        let (paths, directory) = file.prepare()?;
        let [(path, false)] = paths.entries() else {
            panic!("expected a single regular file")
        };
        let directory = directory.unwrap();
        kade_paths::check_private_directory(directory.path())?;
        assert_eq!(*path, directory.path().join("note.md"));
        assert_eq!(kade_paths::read_private(path, 16)?.unwrap(), b"hello");
        drop(directory);
        assert!(!path.exists());

        let escape = FileDrag::Preview("/remote/..".into(), Arc::default());
        escape.prepare().unwrap_err();

        let existing = tempfile::tempdir()?;
        let folder = FileDrag::Saved {
            path: existing.path().into(),
            directory: true,
        };
        let (paths, stage) = folder.prepare()?;
        assert!(stage.is_none());
        assert_eq!(paths.entries(), [(existing.path().to_path_buf(), true)]);
        assert!(fs::read_dir(existing.path())?.next().is_none());
        Ok(())
    }
}
