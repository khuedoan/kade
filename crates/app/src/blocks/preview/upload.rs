use super::content;
use super::drag::{self, FileDrag, RemoteFile};
use crate::blocks::terminal::insert::{Insertion, PendingInsert};
use crate::components::buttons::toolbar_button;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::feedback::Feedback;
use crate::components::preview;
use crate::theme::Ui;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::workspace::WorkspaceView;
use crate::{layout, window};
use gpui::{ClipboardItem, Context, Div, PathPromptOptions};
use kade_client::PaneId;
use kade_client::connection::Client;
use kade_client::files::{CopyEvent, CopyOptions, LocalTargets, RemoteTarget, Transfer};
use kade_protocol::filesystem::host_path;
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

pub(crate) enum Upload {
    Remote(RemoteFile),
    File(PathBuf),
    Image(gpui::Image),
}

fn image_extension(format: &gpui::ImageFormat) -> &'static str {
    match format.mime_type() {
        "image/svg+xml" => "svg",
        "image/ico" => "ico",
        mime => image::ImageFormat::from_mime_type(mime)
            .and_then(|format| format.extensions_str().first().copied())
            .unwrap_or("bin"),
    }
}

impl Upload {
    pub(in crate::blocks) fn label(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Remote(file) => format!("{}:{}", file.client.target_id(), file.path),
            Self::Image(_) => self.name(),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::File(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Self::Remote(file) => file.name().to_owned(),
            Self::Image(image) => format!("Clipboard.{}", image_extension(&image.format)),
        }
    }
}

enum Batch {
    Upload {
        client: Arc<Client>,
        files: Vec<Upload>,
        recursive: bool,
    },
    Download(RemoteFile),
}

struct Inserted {
    paths: Vec<String>,
    scratch: Option<TempDir>,
}

impl Batch {
    fn names(&self) -> Arc<[String]> {
        match self {
            Self::Download(file) => Arc::new([file.name().to_owned()]),
            Self::Upload { files, .. } => files.iter().map(Upload::name).collect(),
        }
    }

    fn copy(
        self,
        names: &[String],
        progress: &async_channel::Sender<(usize, u8)>,
    ) -> anyhow::Result<Inserted> {
        let mut update = super::report_changes(progress);
        let mut copy = |batch: Transfer<'_>| {
            batch.copy(
                |event| {
                    if let CopyEvent::Progress {
                        index, done, total, ..
                    } = event
                    {
                        update((index, super::percent(done, total)));
                    }
                },
                || Ok(progress.closed()),
            )
        };
        let (paths, scratch) = match self {
            Self::Download(file) => {
                let (scratch, target) = drag::private_copy(file.name())?;
                let paths = copy(Transfer::Download(
                    &file.client,
                    LocalTargets::new(&[(&file.path, &target)]),
                    CopyOptions::new(file.directory),
                ))?;
                (paths, Some(scratch))
            }
            Self::Upload {
                client,
                files,
                recursive,
            } => {
                let target = RemoteTarget::Private(&client);
                let options = CopyOptions::new(recursive);
                let paths = match files.as_slice() {
                    [Upload::Image(image)] => {
                        copy(Transfer::Bytes(&[(&names[0], &image.bytes)], &client))?
                    }
                    [Upload::Remote(file)] => copy(Transfer::Relay(
                        &file.client,
                        &[(&file.path, target)],
                        options,
                    ))?,
                    files => {
                        let batch = files
                            .iter()
                            .map(|source| match source {
                                Upload::File(path) => Ok((path.as_path(), target)),
                                _ => anyhow::bail!("Choose files from one source"),
                            })
                            .collect::<anyhow::Result<Vec<_>>>()?;
                        copy(Transfer::Upload(&batch, options))?
                    }
                };
                (paths, None)
            }
        };
        Ok(Inserted {
            paths: paths
                .into_iter()
                .map(|path| {
                    path.into_os_string()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Invalid file path"))
                })
                .collect::<anyhow::Result<_>>()?,
            scratch,
        })
    }
}

pub(crate) struct ActiveTransfer {
    names: Arc<[String]>,
    index: usize,
    percent: u8,
}

impl ActiveTransfer {
    pub(crate) fn notice(&self, ui: Ui, width: i32, cx: &Context<Desktop>) -> Div {
        use crate::components::chrome::Pressable as _;

        let label = if self.names.len() == 1 {
            "Copying".to_owned()
        } else {
            format!("Copying {} of {}", self.index + 1, self.names.len())
        };

        let cancel = toolbar_button(ui, "cancel-copy", "x", "Cancel copy · Esc")
            .on_press(cx.listener(|app, _, _, cx| app.input.cancel_copy(&mut app.feedback, cx)));
        preview::transfer_notice(
            ui,
            layout::logical_pixels(width),
            WINDOW_CONTROLS_HEIGHT,
            self.names[self.index].clone(),
            label,
            self.percent,
            cancel,
        )
    }
}

impl Desktop {
    fn focus_for_insert(&mut self, pane: PaneId, cx: &mut Context<Self>) -> bool {
        if self.overlay.palette.is_some()
            || self.input.keyboard.copy_mode.is_some()
            || self.previews.file_dialog_open(&self.input)
            || self.input.keyboard.pending_paste.is_some()
            || !self.workspace.active_tab_in_scope()
            || !self.workspace.live_input(pane)
        {
            return false;
        }

        self.focus_id(pane, cx);
        self.workspace.layout().focused() == Some(pane)
    }

    pub(crate) fn drop_file(&mut self, pane: PaneId, file: &FileDrag, cx: &mut Context<Self>) {
        match file {
            FileDrag::Saved { path, .. } => self.insert_paths(pane, &[path.to_path_buf()], cx),
            FileDrag::Preview(path, _) => {
                self.insert_paths(pane, &[PathBuf::from(path.as_ref())], cx);
            }
            FileDrag::Remote(file, _) => {
                if host_path(&file.path).is_err() || !self.focus_for_insert(pane, cx) {
                    return;
                }
                match self.workspace.host().remote_client() {
                    None => self.input.start_copy(
                        &self.workspace,
                        &mut self.feedback,
                        Batch::Download(file.clone()),
                        cx,
                    ),
                    Some(client) if client.target_id() == file.client.target_id() => {
                        self.workspace.send_file_paths(
                            &self.settings,
                            &[file.path.to_string()],
                            cx,
                        );
                    }
                    Some(_) => self.input.confirm_upload(
                        &self.workspace,
                        pane,
                        vec![Upload::Remote(file.clone())],
                        cx,
                    ),
                }
            }
        }
    }

    pub(crate) fn insert_paths(&mut self, pane: PaneId, paths: &[PathBuf], cx: &mut Context<Self>) {
        if !(1..=8).contains(&paths.len())
            || paths.iter().any(|path| {
                !path.is_absolute()
                    || path
                        .to_str()
                        .is_none_or(|name| name.chars().any(char::is_control))
            })
        {
            return self
                .feedback
                .show("Choose up to eight files or folders with valid paths", cx);
        }

        if !self.focus_for_insert(pane, cx) {
            return;
        }
        if self.workspace.host().is_remote() {
            return self.input.confirm_upload(
                &self.workspace,
                pane,
                paths.iter().cloned().map(Upload::File).collect(),
                cx,
            );
        }
        {
            let paths = paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            self.workspace.send_file_paths(&self.settings, &paths, cx);
        }
    }

    pub(crate) fn insert_file(&self, folder: bool, cx: &Context<Self>) {
        if !self.workspace.can_insert_file(&self.input) {
            return;
        }

        let Some(pane) = self.workspace.layout().focused() else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            starting_directory: None,
            files: !folder,
            directories: folder,
            multiple: true,
            prompt: Some(
                if folder {
                    "Insert folder"
                } else {
                    "Insert file"
                }
                .into(),
            ),
        });

        Self::on_ready(
            cx,
            async move { picked.await? },
            move |app, selection, cx| match selection {
                Ok(Some(paths))
                    if (folder || paths.len() > 1)
                        && app.workspace.file_pane() == Some(pane)
                        && app.machines.is_visible_host(cx) =>
                {
                    app.insert_paths(pane, &paths, cx);
                }
                Ok(Some(paths)) if app.workspace.file_pane() == Some(pane) => {
                    app.start_upload(paths.into_iter().map(Upload::File).collect(), false, cx);
                }
                Err(error) => app
                    .feedback
                    .show(format!("Cannot choose file. {error}"), cx),
                _ => (),
            },
        )
        .detach();
    }

    pub(crate) fn paste_image(&mut self, image: gpui::Image, cx: &mut Context<Self>) {
        if self.workspace.host().is_remote() {
            self.start_upload(vec![Upload::Image(image)], false, cx);
            return;
        }
        self.paste_local_image(image, cx);
    }

    fn paste_local_image(&mut self, image: gpui::Image, cx: &mut Context<Self>) {
        use gpui::AppContext as _;

        let copy = cx.background_spawn(async move {
            let suffix = format!(".{}", image_extension(&image.format));
            content::temporary_copy("kade-clipboard-", &suffix, &image.bytes)
        });

        let task = Self::on_ready(cx, copy, move |app, result, cx| {
            let Some(input) = app.finish_paste(cx) else {
                return;
            };

            let copy = match result {
                Ok(copy) => copy,
                Err(error) => {
                    return app.feedback.show(format!("Cannot save image. {error}"), cx);
                }
            };

            if copy.is_absolute()
                && let Some(path) = copy.to_str()
                && let Ok(text) = kade_terminal::Emulator::quote_file_paths(&[path.to_owned()])
                && app.replay_input(input, Some(text), cx)
            {
                content::keep_until_quit(copy, cx);
            } else {
                app.feedback
                    .show("Cannot insert the image path in this pane.", cx);
            }
        });

        self.input
            .begin_paste(&self.workspace, &mut self.feedback, task, None, cx);
    }

    pub(in crate::blocks) fn start_upload(
        &mut self,
        files: Vec<Upload>,
        recursive: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.workspace.host().remote_client() else {
            return;
        };
        if files.is_empty()
            || !self.workspace.can_insert_file(&self.input)
            || !self.machines.is_visible_host(cx)
        {
            return;
        }

        self.input.start_copy(
            &self.workspace,
            &mut self.feedback,
            Batch::Upload {
                client: Arc::clone(client),
                files,
                recursive,
            },
            cx,
        );
    }
}

impl InputState {
    fn confirm_upload(
        &mut self,
        workspace: &WorkspaceView,
        pane: PaneId,
        files: Vec<Upload>,
        cx: &mut Context<Desktop>,
    ) {
        self.keyboard.pending_insert = Some(PendingInsert {
            pane,
            claim: workspace.panes()[&pane].claim_key,
            content: Insertion::Upload(files),
        });
        cx.notify();
    }

    fn start_copy(
        &mut self,
        workspace: &WorkspaceView,
        feedback: &mut Feedback,
        batch: Batch,
        cx: &mut Context<Desktop>,
    ) {
        let Some(pane) = workspace.layout().focused() else {
            return;
        };
        let names = batch.names();
        let transfer = ActiveTransfer {
            names: Arc::clone(&names),
            index: 0,
            percent: 0,
        };

        feedback.dismiss();
        let task = window::with_progress(
            cx,
            move |progress| batch.copy(&names, progress),
            |app, (index, percent)| {
                if let Some(transfer) = app
                    .input
                    .keyboard
                    .pending_paste
                    .as_mut()
                    .and_then(|paste| paste.transfer.as_mut())
                {
                    transfer.index = index;
                    transfer.percent = percent;
                }
            },
            move |app, result, cx| {
                let Some(input) = app.finish_paste(cx) else {
                    return;
                };

                let Inserted { paths, scratch } = match result {
                    Ok(paths) => paths,
                    Err(error) => {
                        return app
                            .feedback
                            .show(format!("Cannot copy file. {error:#}"), cx);
                    }
                };

                let Ok(quoted) = kade_terminal::Emulator::quote_file_paths(&paths) else {
                    return app.feedback.show("Copy complete. Invalid paths.", cx);
                };

                if !app.accepts_composition(pane) {
                    cx.write_clipboard(
                        gpui::ClipboardKind::Standard,
                        ClipboardItem::new_string(quoted),
                    );
                    app.feedback.show("Copy complete. Paths copied.", cx);
                } else if !app.replay_input(input, Some(quoted), cx) {
                    return;
                }
                if let Some(scratch) = scratch {
                    content::keep_until_quit(scratch, cx);
                } else {
                    for path in paths {
                        app.previews.remember_path(path);
                    }
                }
            },
        );

        self.begin_paste(workspace, feedback, task, Some(transfer), cx);
    }

    fn cancel_copy(&mut self, feedback: &mut Feedback, cx: &mut Context<Desktop>) {
        if self
            .keyboard
            .pending_paste
            .take_if(|paste| paste.transfer.is_some())
            .is_some()
        {
            feedback.show("Copy canceled", cx);
        }
    }
}
