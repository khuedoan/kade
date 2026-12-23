use super::buttons::toolbar_button;
use super::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::blocks::preview::{ActiveTransfer, FileDrag};
use crate::components::chrome::Pressable as _;
use crate::workspace::UndoNotice;
use gpui::prelude::*;
use gpui::{Context, Div, Role, SharedString, Task, px};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

impl Feedback {
    pub(crate) fn defer_host_error(&mut self, message: impl Into<SharedString>) {
        self.host_error = Some(message.into());
    }
}
