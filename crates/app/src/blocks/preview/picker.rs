use super::targets::{self, Targets};
use super::{FileView, PreviewRequest};
use crate::actions::{Command, FileEntry, FilePicker, Page, Palette, PaletteItems};
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use anyhow::Result;
use gpui::Context;
use kade_client::PaneId;
use kade_preview::navigation::Selection;
use std::mem;
use std::sync::Arc;

impl Desktop {
    pub(crate) fn preview_files(
        &mut self,
        pane: Option<PaneId>,
        request: PreviewRequest,
        cx: &mut Context<Self>,
    ) {
        use gpui::AppContext as _;

        let explicit_path = matches!(
            request,
            PreviewRequest::Path(_) | PreviewRequest::QuickPath(_)
        );
        if explicit_path
            && let Some(Palette {
                page: Page::FileLinks(picker),
                ..
            }) = self.overlay.accept_palette()
        {
            return self.show_files(
                request,
                Ok(Targets {
                    paths: picker.paths,
                    pointed: None,
                }),
                cx,
            );
        }

        let Some(id) = pane else {
            if explicit_path {
                self.show_files(request, Ok(Targets::default()), cx);
            }
            return;
        };
        let Some(pane) = self.workspace.panes().get(&id) else {
            return;
        };
        let bounds = pane.terminal_bounds.get();
        let process = pane.process;
        let Some(terminal) = self.workspace.screen_mut(id) else {
            return;
        };
        if !terminal.accepts_pointer() && !explicit_path {
            return;
        }

        let pointer = match request {
            PreviewRequest::Point(position) => bounds
                .filter(|bounds| bounds.contains(&position))
                .map(|bounds| terminal.cell_at(position, bounds)),
            _ => None,
        };
        let candidates = match terminal.preview_candidates(pointer) {
            Ok(files) if !files.is_empty() => files,
            other => {
                return self.show_files(
                    request,
                    other.map(|_| Targets::default()).map_err(Into::into),
                    cx,
                );
            }
        };

        let Some(process) = process else {
            return;
        };
        let host = self.workspace.host().clone();
        let (pending, canceled) = async_channel::bounded(1);
        self.overlay.open_palette(
            &mut self.workspace,
            &mut self.input,
            Palette {
                page: Page::FileLinks(FilePicker {
                    search: Some(pending),
                    paths: Vec::new(),
                }),
                notice: Some("Finding files…".into()),
                ..Default::default()
            },
        );

        let cancel = canceled.clone();
        let lookup =
            cx.background_spawn(
                async move { targets::discover(&host, process, &candidates, &cancel) },
            );
        Self::on_ready(cx, lookup, move |app, result, cx| {
            if canceled.is_closed() {
                return;
            }

            if app.workspace.focused_pane() == Some(id) {
                app.show_files(request, result, cx);
            } else {
                app.overlay
                    .dismiss_palette(&mut app.workspace, &mut app.input);
            }

            cx.notify();
        })
        .detach();
    }

    fn show_files(
        &mut self,
        request: PreviewRequest,
        mut result: Result<Targets>,
        cx: &mut Context<Self>,
    ) {
        if matches!(request, PreviewRequest::Pick)
            && let Ok(files) = &mut result
            && files.paths.len() > 1
            && let Some(Palette {
                page: Page::FileLinks(picker),
                notice,
                ..
            }) = &mut self.overlay.palette
        {
            picker.paths = mem::take(&mut files.paths);
            picker.search = None;
            *notice = None;
            return;
        }

        self.overlay
            .dismiss_palette(&mut self.workspace, &mut self.input);
        let quick = matches!(
            request,
            PreviewRequest::Point(_) | PreviewRequest::QuickPath(_)
        );
        let (paths, index) = match (request, result) {
            (PreviewRequest::Path(path) | PreviewRequest::QuickPath(path), files) => {
                let paths = files.map_or_default(|files| files.paths);
                paths
                    .iter()
                    .position(|link| *link == path)
                    .map_or_else(|| (vec![path], 0), |index| (paths, index))
            }
            (_, Err(error)) => {
                return self
                    .feedback
                    .show(format!("Cannot find files. {error}"), cx);
            }
            (_, Ok(files)) if files.paths.is_empty() => {
                return self.feedback.show("No files in this view", cx);
            }
            (_, Ok(files)) => (files.paths, files.pointed.unwrap_or_default()),
        };

        if let Some(file) = Selection::open(paths.into(), index, |path| {
            FileView::load(self.workspace.host().clone(), path, cx)
        }) {
            if quick {
                self.previews.preview = Some(file);
            } else {
                self.open_file_pane(file, cx);
            }
        }
    }
}

impl Overlay {
    pub(crate) fn open_file_path(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        pane: Option<PaneId>,
        entry: FileEntry,
    ) {
        if matches!(entry, FileEntry::Download) && !workspace.host().is_remote() {
            return;
        }

        let selected = pane.and_then(|id| {
            workspace
                .screen_mut(id)?
                .selected_file_path()
                .ok()
                .flatten()
        });
        self.confirm_file_path(workspace, input, selected, entry);
    }

    pub(crate) fn confirm_file_path(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        selected: Option<String>,
        entry: FileEntry,
    ) {
        let mut palette = Palette {
            page: Page::FilePath(entry),
            ..Palette::default()
        };
        if let Some(path) = selected {
            palette.insert_query_text(&path);
        }

        self.open_palette(workspace, input, palette);
    }
}

impl WorkspaceView {
    pub(super) fn file_pane(&self) -> Option<PaneId> {
        self.focused_pane().filter(|_| self.host().is_remote())
    }

    pub(crate) fn file_path_items(&self, palette: &Palette) -> PaletteItems<'_> {
        let path = palette.query.as_str();
        if self.host().absolute_path(path) && !path.ends_with('/') {
            let path = Arc::<str>::from(path);
            let preview = (
                Command::PreviewHostFile(Arc::clone(&path)),
                "Preview file",
                "",
            );
            if !self.host().is_remote() {
                return vec![preview];
            }

            let save = (Command::SaveHostFile(path), "Choose where to save", "");
            if matches!(palette.page, Page::FilePath(FileEntry::Preview)) {
                vec![preview, save]
            } else {
                vec![save, preview]
            }
        } else {
            Vec::new()
        }
    }
}
