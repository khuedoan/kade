use super::{Input, apply_settings, edit, read_settings, validate};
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
    pub(super) fn start(cx: &App, mut previous: Result<Input, String>) -> Self {
        let (reload, changes) = async_channel::bounded(1);
        let (tx, rx) = async_channel::bounded(1);
        let signal = reload.clone();
        let executor = cx.background_executor().clone();
        let task = cx.background_spawn(async move {
            let mut manual = false;
            loop {
                let wake = signal.clone();
                let _watcher = kade_paths::config().ok().and_then(|dir| {
                    observe_files(&[dir.join("config.lua"), dir.join(edit::FILE)], move || {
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

fn inputs(file: &Path) -> BTreeSet<PathBuf> {
    let mut pending = vec![file.to_owned()];
    if let Some(parent) = file.parent() {
        pending.push(parent.to_owned());
    }
    let mut inputs = BTreeSet::new();
    while let Some(path) = pending.pop() {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        let Some(dir) = parent.canonicalize().ok().filter(|p| p.is_dir()) else {
            pending.push(parent.to_owned());
            continue;
        };
        let path = dir.join(name);
        if inputs.insert(path.clone())
            && let Ok(target) = path.read_link()
        {
            pending.push(dir.join(target));
        }
    }
    inputs
}

#[cfg(test)]
fn observe(file: &Path, wake: impl Fn() + Send + 'static) -> notify::Result<RecommendedWatcher> {
    observe_files(&[file.to_owned()], wake)
}

fn observe_files(
    paths: &[PathBuf],
    wake: impl Fn() + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    let files: BTreeSet<_> = paths.iter().flat_map(|path| inputs(path)).collect();
    let dirs = files
        .iter()
        .filter_map(|file| file.parent().map(Path::to_owned))
        .collect::<BTreeSet<_>>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if event.map_or(true, |event| {
            event.need_rescan()
                || (!event.kind.is_access()
                    && (event.paths.is_empty()
                        || event
                            .paths
                            .iter()
                            .any(|path| files.iter().any(|file| file.starts_with(path)))))
        }) {
            wake();
        }
    })?;
    let mut paths = watcher.paths_mut();
    for dir in dirs {
        paths.add(&dir, RecursiveMode::NonRecursive)?;
    }
    paths.commit()?;
    Ok(watcher)
}

#[cfg(test)]
mod tests;
