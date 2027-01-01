//! Per-user locations, private state files and local directory operations.
#![deny(unsafe_code)]

pub mod directories;
pub mod policy;
mod private;
pub mod transfer;

use ::directories::{BaseDirs, UserDirs};
pub use private::{
    check_private_directory, create_private, install_private, lock, open_private,
    private_directory, private_tempdir_in, read_private, remove_state_file, replace_private,
    replace_private_committed, wait_for_lock,
};
pub use std::fs::canonicalize;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::{env, io, result};
use thiserror::Error;
use xdg::BaseDirectories;

/// File lookup, path validation or directory enumeration failed.
#[derive(Debug, Error)]
pub enum Error {
    /// No absolute path is available for this user location.
    #[error("Missing {0} directory")]
    MissingDirectory(&'static str),
    /// A user request or a host reply contained an invalid path.
    #[error("Invalid {0} path")]
    InvalidPath(&'static str),
    /// A path did not name a regular file.
    #[error("Choose a regular file")]
    NotFile,
    /// The requested file exceeds the preview limit.
    #[error("The file is too large to preview")]
    PreviewTooLarge,
    /// The pointed name is not in the candidate list.
    #[error("Invalid file index")]
    InvalidIndex,
    /// A listing exceeds the input or output budget.
    #[error("{0} exceeds the listing limit")]
    ListLimit(&'static str),
    /// The filesystem rejected a lookup for a selected file.
    #[error("{0}: {1}")]
    Lookup(String, #[source] io::Error),
    /// Git could not start.
    #[error("Git is required to list worktrees")]
    GitUnavailable(#[source] io::Error),
    /// Git did not return a worktree list.
    #[error("Cannot list Git worktrees in this terminal ({0})")]
    GitFailed(ExitStatus),
    /// The system rejected a filesystem or process operation.
    #[error(transparent)]
    Io(#[from] io::Error),
}

type Result<T> = result::Result<T, Error>;

/// Raise the process's soft descriptor limit up to the requested count or the hard limit.
///
/// # Errors
/// Returns an error if the operating system rejects the increase.
pub fn reserve_file_descriptors(needed: u64) -> io::Result<()> {
    use rustix::process::{Resource, getrlimit, setrlimit};

    let mut limit = getrlimit(Resource::Nofile);
    let target = limit.maximum.map_or(needed, |maximum| maximum.min(needed));
    if limit.current.is_some_and(|current| current < target) {
        limit.current = Some(target);
        setrlimit(Resource::Nofile, limit)?;
    }
    Ok(())
}

/// Absolute home directory of the current user.
///
/// # Errors
/// Returns an error if the home directory cannot be determined.
pub fn home() -> Result<PathBuf> {
    BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_owned())
        .filter(|path| path.is_absolute())
        .ok_or(Error::MissingDirectory("home"))
}

/// Initial folder for the save dialog. Use home when the user has no downloads folder.
#[must_use]
pub fn downloads() -> Option<PathBuf> {
    let dirs = UserDirs::new()?;
    Some(
        dirs.download_dir()
            .unwrap_or_else(|| dirs.home_dir())
            .to_owned(),
    )
}

#[cfg(target_os = "ios")]
fn application_support() -> Result<PathBuf> {
    Ok(home()?.join("Library/Application Support/Kade"))
}

/// Directory for user settings. Recheck when the desktop reloads its configuration.
///
/// # Errors
/// Returns an error if the settings location cannot be determined.
pub fn config() -> Result<PathBuf> {
    #[cfg(target_os = "ios")]
    return Ok(application_support()?.join("config"));
    #[cfg(not(target_os = "ios"))]
    BaseDirectories::with_prefix("kade")
        .get_config_home()
        .ok_or(Error::MissingDirectory("configuration"))
}

fn data(name: &str) -> Result<PathBuf> {
    #[cfg(target_os = "ios")]
    return Ok(application_support()?.join("data").join(name));
    #[cfg(not(target_os = "ios"))]
    Ok(BaseDirectories::with_prefix("kade")
        .get_data_home()
        .ok_or(Error::MissingDirectory("user data"))?
        .join(name))
}

/// Directory for saved hosts and their display order.
///
/// # Errors
/// Returns an error if the data location cannot be determined.
pub fn hosts() -> Result<PathBuf> {
    data("hosts")
}

/// Device identity. Keep existing keys and paired devices together.
///
/// # Errors
/// Returns an error if the identity location cannot be determined.
pub fn identity() -> Result<PathBuf> {
    if let Some(path) = env::var_os("KADE_IDENTITY_FILE") {
        return Ok(path.into());
    }
    data("peer.key")
}

fn device_file(extension: &str) -> Result<PathBuf> {
    let mut path = identity()?;
    if !path.add_extension(extension) {
        return Err(Error::InvalidPath("device identity"));
    }
    Ok(path)
}

/// Access grants for the selected device identity.
///
/// # Errors
/// Fails if the device key has no usable location.
pub fn device_grants() -> Result<PathBuf> {
    device_file("paired.json")
}

/// Shared host directory for the selected device identity.
///
/// # Errors
/// Fails if the device key has no usable location.
pub fn shared_hosts() -> Result<PathBuf> {
    device_file("hosts.json")
}

/// Root for persistent application state.
///
/// # Errors
/// Returns an error if the state location cannot be determined.
pub fn state() -> Result<PathBuf> {
    #[cfg(target_os = "ios")]
    return Ok(application_support()?.join("state"));
    #[cfg(not(target_os = "ios"))]
    BaseDirectories::with_prefix("kade")
        .get_state_home()
        .ok_or(Error::MissingDirectory("state"))
}

/// Directory for desktop layouts.
///
/// # Errors
/// Returns an error if the layout location cannot be determined.
pub fn desktop() -> Result<PathBuf> {
    Ok(state()?.join("desktop"))
}

/// Default workspace socket directory shared by the host, its clients and the publisher.
#[must_use]
pub fn workspace_dir() -> Option<PathBuf> {
    let dirs = BaseDirectories::new();
    let runtime = dirs.runtime_dir.map(|dir| dir.join("kade"));
    // Linux logins must agree on the runtime directory to share one workspace.
    if cfg!(target_os = "macos") {
        runtime.or_else(|| Some(dirs.state_home?.join("kade/run")))
    } else {
        runtime
    }
}
