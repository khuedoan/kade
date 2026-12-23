use async_channel::Sender;
use gpui::{App, AppContext as _, Task};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

enum Request {
    Manual,
    Changed,
}

pub(super) struct Watch {
    reload: Sender<Request>,
    _task: Task<()>,
}

impl Watch {
    pub(super) fn reload(&self) {
        drop(self.reload.force_send(Request::Manual));
    }
}
