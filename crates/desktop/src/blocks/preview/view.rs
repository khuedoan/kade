//! A file selection owns one document. Only that document can receive its replies.

use super::content::{self, PreviewFile};
use super::pdf::{PageChange, Pdf};
use super::targets;
use crate::components::preview::FilePreview;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, Keystroke, ScrollHandle, Subscription, Task,
};
use std::path::PathBuf;

pub(crate) struct FileView {
    document: Entity<Document>,
    _updates: Subscription,
}

pub(super) struct Document {
    task: Task<()>,
    content: FilePreview,
    scroll: ScrollHandle,
    file: Option<PreviewFile>,
    viewer: Viewer,
}

enum Viewer {
    New,
    Preparing { _copy: Task<()> },
    Ready(PathBuf),
    Failed(String),
}
