use super::{Source, apply_settings, read_settings, validate};
use crate::file_watch::observe;
use async_channel::Sender;
use gpui::{App, AppContext as _, Task};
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
    pub(super) fn start(cx: &App, mut previous: Result<Source, String>) -> Self {
        let (reload, changes) = async_channel::bounded(1);
        let (tx, rx) = async_channel::bounded(1);
        let signal = reload.clone();
        let executor = cx.background_executor().clone();
        let task = cx.background_spawn(async move {
            let mut manual = false;
            loop {
                let wake = signal.clone();
                let _watcher = kade_paths::config().ok().and_then(|dir| {
                    observe(&dir.join("config.lua"), move || {
                        drop(wake.try_send(Request::Changed));
                    })
                    .inspect_err(|_| {
                        tracing::warn!("Cannot watch desktop settings. Use Reload configuration");
                    })
                    .ok()
                });

                let current = read_settings();
                if manual || current != previous {
                    previous = current.clone();
                    if tx.send(validate(current)).await.is_err() {
                        return;
                    }
                }

                let Ok(request) = changes.recv().await else {
                    return;
                };
                manual = matches!(request, Request::Manual);
                if !manual {
                    executor.timer(Duration::from_millis(75)).await;
                    manual = matches!(changes.try_recv(), Ok(Request::Manual));
                }
            }
        });
        cx.spawn(async move |cx| {
            while let Ok(result) = rx.recv().await {
                cx.update(|cx| apply_settings(result, cx));
            }
        })
        .detach();

        Self {
            reload,
            _task: task,
        }
    }

    pub(super) fn reload(&self) {
        drop(self.reload.force_send(Request::Manual));
    }
}

#[cfg(test)]
mod tests;
