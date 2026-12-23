use super::content;
use super::drag::{self, FileDrag, RemoteFile};
use crate::components::buttons::toolbar_button;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::feedback::Feedback;
use crate::components::preview;
use crate::theme::Ui;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::{layout, window};
use gpui::{ClipboardItem, Context, Div, PathPromptOptions};
use kade_client::connection::Client;
use kade_client::files::{CopyEvent, CopyOptions, LocalTargets, RemoteTarget, Transfer};
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

pub(crate) enum Upload {
    Remote(RemoteFile),
    File(PathBuf),
    Image(gpui::Image),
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
            Self::Image(image) => format!("Clipboard.{}", image.format.extension()),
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

impl InputState {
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
