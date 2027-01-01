use crate::actions;
use crate::actions::{Command, DirectoryAction, Page, Palette, PaletteItems};
use crate::blocks::preview::Previews;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::PaneId;
#[cfg(test)]
use kade_paths::directories::Directory;
use kade_protocol::ProcessRef;
use std::path::Path;
use std::slice;

impl Desktop {
    pub(crate) fn insert_host_path(&mut self, pane: PaneId, path: String, cx: &mut Context<Self>) {
        if self.accepts_composition(pane)
            && self
                .workspace
                .send_file_paths(&self.settings, slice::from_ref(&path), cx)
        {
            self.previews.remember_path(path);
        } else {
            self.feedback.show("Cannot insert a path in this pane.", cx);
        }
    }
}

impl Overlay {
    pub(crate) fn browse_directory(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        action: DirectoryAction,
        path: String,
        cx: &Context<Desktop>,
    ) {
        use gpui::AppContext as _;

        let host = workspace.host().clone();
        let include_files = matches!(action, DirectoryAction::Insert(_));
        let mut picker = Palette::new(Page::Directory {
            action,
            listing: None,
        });
        picker.notice = Some("Reading directory…".into());

        let listing = cx.background_spawn(async move { host.list_directory(path, include_files) });
        picker.load = Some(Desktop::on_ready(cx, listing, move |app, result, cx| {
            if let Some(Palette {
                page: Page::Directory { listing, .. },
                load,
                notice,
                ..
            }) = app.overlay.palette.as_mut()
            {
                *load = None;

                match result {
                    Ok(directory) => {
                        *notice = directory.truncated.then(|| {
                            "Partial list. Enter a full path to browse another folder.".into()
                        });
                        *listing = Some(directory);
                    }
                    Err(error) => *notice = Some(format!("Cannot list directory. {error}")),
                }

                cx.notify();
            }
        }));

        self.open_palette(workspace, input, picker);
    }

    pub(crate) fn pick_worktree(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        process: ProcessRef,
        cx: &Context<Desktop>,
    ) {
        use gpui::AppContext as _;

        let host = workspace.host().clone();
        let mut picker = Palette::new(Page::Worktrees(Vec::new()));
        picker.notice = Some("Reading Git worktrees…".into());
        let listing = cx.background_spawn(async move { host.worktrees(process) });
        picker.load = Some(Desktop::on_ready(cx, listing, |app, result, cx| {
            if let Some(Palette {
                page: Page::Worktrees(paths),
                notice,
                load,
                ..
            }) = app.overlay.palette.as_mut()
            {
                *load = None;
                match result {
                    Ok(found) => {
                        *notice = found.is_empty().then(|| "No Git worktrees found.".into());
                        *paths = found;
                    }
                    Err(error) => *notice = Some(error.to_string()),
                }
                cx.notify();
            }
        }));
        self.open_palette(workspace, input, picker);
    }
}

impl Previews {
    pub(crate) fn remember_path(&mut self, path: String) {
        self.recent_paths.retain(|old| old != &path);
        self.recent_paths.insert(0, path);
        self.recent_paths.truncate(20);
    }
}

impl Palette {
    pub(crate) fn directory_items(&self) -> PaletteItems<'_> {
        let Page::Directory {
            action, listing, ..
        } = &self.page
        else {
            return vec![];
        };

        let browse = |path| Command::BrowseDirectory(*action, path);
        let input = self.query.as_str();
        if input.starts_with('/') || input.starts_with('~') || Path::new(input).is_absolute() {
            return vec![(browse(input.to_owned()), "Browse directory", input)];
        }
        let Some(directory) = listing else {
            return vec![];
        };

        let path = Path::new(&directory.path);
        let mut rows = Vec::new();
        if input.is_empty() {
            let (command, label) = match action {
                DirectoryAction::OpenTab => (
                    Command::NewInDirectory(directory.path.clone()),
                    "Open terminal here",
                ),
                DirectoryAction::Insert(pane) => (
                    Command::PastePath(*pane, directory.path.clone()),
                    "Insert this folder",
                ),
                DirectoryAction::Copy => (
                    Command::CopyPath(directory.path.clone()),
                    "Copy this folder path",
                ),
            };
            rows.push((command, label, directory.path.as_str()));
        }

        let posix = directory.path.starts_with('/');
        let parent = if posix {
            directory
                .path
                .rsplit_once('/')
                .filter(|_| directory.path != "/")
                .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
        } else {
            path.parent().and_then(Path::to_str)
        };
        if let Some(parent) = parent
            && (input.is_empty() || input == "..")
        {
            rows.push((browse(parent.into()), "Parent directory", parent));
        }

        let filter = input.to_lowercase();
        let child = |name: &str| {
            if posix {
                format!("{}/{}", directory.path.trim_end_matches('/'), name)
            } else {
                path.join(name).to_string_lossy().into_owned()
            }
        };

        for name in &directory.names {
            if actions::matches_query(&filter, [name]) {
                rows.push((browse(child(name)), name.as_str(), "Browse"));
            }
        }

        if let DirectoryAction::Insert(pane) = action {
            for name in directory.files.iter().flatten() {
                if actions::matches_query(&filter, [name]) {
                    rows.push((
                        Command::PastePath(*pane, child(name)),
                        name.as_str(),
                        "Insert",
                    ));
                }
            }
        }

        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_keep_posix_separators() {
        let palette = Palette {
            page: Page::Directory {
                action: DirectoryAction::OpenTab,
                listing: Some(Directory {
                    path: "/home".into(),
                    names: vec!["builder".into()],
                    files: None,
                    truncated: false,
                }),
            },
            ..Default::default()
        };

        let rows = palette.directory_items();
        assert!(matches!(&rows[1].0,Command::BrowseDirectory(_, parent) if parent=="/"));
        assert!(matches!(&rows[2].0,Command::BrowseDirectory(_, child) if child=="/home/builder"));
    }
}
