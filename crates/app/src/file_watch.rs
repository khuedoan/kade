//! Watch a file and its parent directories across atomic saves and symlink changes.

use kade_paths::directories::watch_filter;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) use kade_paths::directories::watch_inputs as inputs;
pub(crate) fn observe(
    file: &Path,
    wake: impl Fn() + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    let files = inputs(file);
    let dirs = files
        .iter()
        .filter_map(|file| file.parent().map(Path::to_owned))
        .collect::<BTreeSet<_>>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if watch_filter(&event).is_some_and(|matches| matches(&files)) {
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
