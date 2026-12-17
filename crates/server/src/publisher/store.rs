//! Serialize read-modify-write operations across publishers and CLI commands.

use super::Result;
use serde::Serialize;
use std::path::Path;

/// Run the edit under the lock. Return `None` from the edit to keep the file intact.
pub(super) fn update<T: Serialize>(
    path: &Path,
    edit: impl FnOnce() -> Result<Option<T>>,
) -> Result<bool> {
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock = kade_paths::wait_for_lock(Path::new(&lock_path))?;

    let Some(value) = edit()? else {
        return Ok(false);
    };

    kade_paths::replace_private(path, |file| {
        serde_json::to_writer(file, &value)?;
        Ok(())
    })?;
    drop(lock);
    Ok(true)
}
