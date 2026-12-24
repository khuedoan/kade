use super::buttons::toolbar_button;
use super::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::blocks::preview::{ActiveTransfer, FileDrag};
use crate::components::chrome::Pressable as _;
use crate::components::{chrome, preview};
use crate::layout;
use crate::theme::Ui;
use crate::window::{Desktop, with_progress};
use crate::workspace::UndoNotice;
use async_channel::Sender;
use gpui::prelude::*;
use gpui::{Context, Div, Role, SharedString, Task, px};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy)]
pub(crate) enum ErrorDisplay {
    Notice,
    TabPicker,
    SessionPicker,
}

#[derive(Default)]
pub(crate) struct Feedback {
    pub(crate) displayed_undo: Option<UndoNotice>,
    active: Option<Notice>,
    queued: Option<SharedString>,
    host_error: Option<SharedString>,
    downloads: Vec<Download>,
}

struct Download {
    path: Arc<Path>,
    percent: u8,
    _task: Task<()>,
}

struct Notice {
    message: SharedString,
    file: Option<FileDrag>,
    _expiry: Task<()>,
}

impl Desktop {
    pub(crate) fn show_host_error(
        &mut self,
        message: String,
        local: ErrorDisplay,
        cx: &mut Context<Self>,
    ) {
        if !self.machines.is_visible_host(cx) {
            self.feedback.defer_host_error(message);
            cx.notify();
            return;
        }

        match local {
            ErrorDisplay::Notice => self.feedback.show(message, cx),
            ErrorDisplay::TabPicker => self.open_tab_picker(Some(message), cx),
            ErrorDisplay::SessionPicker => self.open_session_picker(Some(message), cx),
        }
    }

    pub(crate) fn present_queued_feedback(&mut self, cx: &mut Context<Self>) {
        let message = self
            .feedback
            .queued
            .take()
            .or_else(|| self.feedback.host_error.take())
            .or_else(|| self.background_host_error(cx));
        if let Some(message) = message {
            self.feedback.show(message, cx);
        }
    }

    fn background_host_error(&self, cx: &mut Context<Self>) -> Option<SharedString> {
        if self.feedback.active.is_some()
            || !self.feedback.downloads.is_empty()
            || self.input.keyboard.pending_paste.is_some()
            || self.overlay.close_review.is_some()
            || self.previews.file_dialog_open(&self.input)
        {
            return None;
        }

        let source = self
            .other_hosts(cx)
            .find_map(|(id, app)| app.feedback.host_error.as_ref().map(|_| id))?;
        let name = self.host_label(source, cx)?;
        let view = self.machines.host_view(source, cx)?;
        let error = view.update(cx, |app, _| app.feedback.host_error.take())?;
        Some(format!("{name} · {error}").into())
    }
}

impl Feedback {
    pub(crate) fn defer(&mut self, message: impl Into<SharedString>) {
        self.queued = Some(message.into());
    }

    pub(crate) fn defer_host_error(&mut self, message: impl Into<SharedString>) {
        self.host_error = Some(message.into());
    }

    pub(crate) fn show(&mut self, message: impl Into<SharedString>, cx: &mut Context<Desktop>) {
        self.notice(message.into(), None, cx);
    }

    fn notice(&mut self, message: SharedString, file: Option<FileDrag>, cx: &mut Context<Desktop>) {
        let timer = cx.background_executor().timer(Duration::from_secs(5));
        let expiry = Desktop::on_ready(cx, timer, |app, (), cx| {
            app.feedback.dismiss();
            cx.notify();
        });

        self.active = Some(Notice {
            message,
            file,
            _expiry: expiry,
        });
        cx.notify();
    }

    #[cfg(all(test, feature = "visual-tests", debug_assertions))]
    pub(crate) fn current_message(&self) -> Option<&str> {
        self.active.as_ref().map(|notice| notice.message.as_ref())
    }

    pub(crate) fn dismiss(&mut self) {
        self.active = None;
    }

    pub(crate) fn saved(&mut self, path: Arc<Path>, directory: bool, cx: &mut Context<Desktop>) {
        self.notice(
            format!("Saved {}", path.display()).into(),
            Some(FileDrag::Saved { path, directory }),
            cx,
        );
    }

    pub(crate) fn track_download(
        &mut self,
        destination: PathBuf,
        write: impl FnOnce(&Path, &Sender<u8>) -> anyhow::Result<()> + Send + 'static,
        finish: impl FnOnce(&mut Self, Arc<Path>, bool, &mut Context<Desktop>) + 'static,
        cx: &mut Context<Desktop>,
    ) {
        if self
            .downloads
            .iter()
            .any(|job| job.path.as_ref() == destination)
        {
            return self.show("Already saving to this path", cx);
        }
        let path: Arc<Path> = destination.into();
        let target = Arc::clone(&path);
        let current = Arc::clone(&path);
        let saved = Arc::clone(&path);
        let task = with_progress(
            cx,
            move |progress| write(&target, progress).map(|()| target.is_dir()),
            move |app, percent| {
                if let Some(job) = app
                    .feedback
                    .downloads
                    .iter_mut()
                    .find(|job| job.path == current)
                {
                    job.percent = percent;
                }
            },
            move |app, result, cx| {
                app.feedback.downloads.retain(|job| job.path != saved);
                match result {
                    Ok(directory) => finish(&mut app.feedback, saved, directory, cx),
                    Err(error) => app
                        .feedback
                        .show(format!("Cannot download file. {error:#}"), cx),
                }
            },
        );
        self.downloads.push(Download {
            path,
            percent: 0,
            _task: task,
        });
        cx.notify();
    }

    pub(crate) fn cancel_download(&mut self, cx: &mut Context<Desktop>) -> bool {
        if self.downloads.pop().is_none() {
            return false;
        }
        self.show("Download canceled", cx);
        true
    }

    pub(crate) fn render(
        &self,
        ui: Ui,
        width: i32,
        transfer: Option<&ActiveTransfer>,
        cx: &Context<Desktop>,
    ) -> Option<Div> {
        if let Some(transfer) = transfer {
            return Some(transfer.notice(ui, width, cx));
        }

        let width = layout::logical_pixels(width);
        if let Some(job) = self.downloads.last() {
            let name = job
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let label = if self.downloads.len() == 1 {
                "Downloading".to_owned()
            } else {
                format!("Downloading · {} active", self.downloads.len())
            };
            let cancel = toolbar_button(ui, "cancel-download", "x", "Cancel download · Esc")
                .on_press(cx.listener(|app, _, _, cx| {
                    app.feedback.cancel_download(cx);
                }));
            return Some(preview::transfer_notice(
                ui,
                width,
                WINDOW_CONTROLS_HEIGHT,
                name,
                label,
                job.percent,
                cancel,
            ));
        }

        let notice = self.active.as_ref()?;
        let message = gpui::div().child(notice.message.clone());
        let message = if let Some(file) = &notice.file {
            file.clone()
                .attach(
                    message
                        .id("saved-download")
                        .debug_selector(|| "saved-download".into())
                        .cursor_pointer(),
                    ui,
                    cx,
                )
                .into_any_element()
        } else {
            message
                .id("desktop-notice")
                .role(Role::Status)
                .aria_label(notice.message.clone())
                .into_any_element()
        };
        Some(
            chrome::dialog(ui, ui.surface)
                .absolute()
                .top(px(WINDOW_CONTROLS_HEIGHT + 12.))
                .right(px(12.))
                .max_w(px((width - 24.).clamp(0., 360.)))
                .px_3()
                .py_2()
                .text_sm()
                .child(message),
        )
    }
}
