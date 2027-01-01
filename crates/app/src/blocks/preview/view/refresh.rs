//! Read once per invalidation. A save during a read supersedes its result.

use super::{Document, Host};
use crate::blocks::preview::targets;
use async_channel::Receiver;
use gpui::Context;
use kade_client::host::FileWatch;
use std::sync::Arc;

impl Document {
    pub(super) fn live(host: Host, path: Arc<str>, cx: &Context<Self>) -> Self {
        // GPUI's deterministic scheduler cannot receive wakes from native watcher threads.
        #[cfg(feature = "visual-tests")]
        if cx.is_test() {
            return Self::load(
                path,
                move |path, progress| targets::read(&host, path, progress),
                cx,
            );
        }
        let watch = host.watch_file(Arc::clone(&path));
        Self::watch(watch.changes().clone(), Some(watch), host, path, cx)
    }

    pub(super) fn watch(
        changes: Receiver<()>,
        watch: Option<FileWatch>,
        host: Host,
        path: Arc<str>,
        cx: &Context<Self>,
    ) -> Self {
        Self::new(cx.spawn(async move |document, cx| {
            let _watch = watch;
            while changes.recv().await.is_ok() {
                let host = host.clone();
                let Some(doc) = document.upgrade() else { break };
                let task = doc.update(cx, |_, cx| {
                    Self::read_file(
                        Arc::clone(&path),
                        move |path, progress| targets::read(&host, path, progress),
                        Some(changes.clone()),
                        cx,
                    )
                });
                drop(doc);
                task.await;
            }
        }))
    }
}
