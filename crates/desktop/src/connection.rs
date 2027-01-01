//! Start the local services shipped with the desktop.

use crate::running_pair::RunningPair;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use anyhow::Context as _;
use anyhow::Result;
pub use kade_client::host::Host;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{io, thread};

/// The `kade` program that belongs to this build.
pub(crate) fn cli() -> io::Result<&'static Path> {
    RunningPair::current().map(RunningPair::cli)
}

/// Start the server for this computer. It outlives the desktop. If another window starts one
/// first, the workspace lock stops this one.
fn start_server() -> io::Result<()> {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut command = Command::new(cli()?);
    command
        .args(["host", "--desktop"])
        .env_remove("KADE_SOCKET");

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || {
        if let Err(error) = child.wait() {
            tracing::warn!(kind = ?error.kind(), "Cannot wait for the Kade server");
        }
    });
    Ok(())
}

pub(crate) fn this_computer() -> Result<Host> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let directory = kade_paths::state()?.join("run");
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let directory =
        kade_paths::workspace_dir().context("Cannot find the private workspace directory")?;
    Ok(Host::local(directory, start_server))
}

pub(crate) fn workspace(path: PathBuf) -> Result<Host> {
    let host = Host::directory(path)?;
    if host.workspace_directory() == kade_paths::workspace_dir().as_deref() {
        return this_computer();
    }
    Ok(host)
}

pub(crate) fn label(host: &Host) -> String {
    if host.is_this_computer() {
        return if cfg!(any(target_os = "ios", target_os = "android")) {
            "No machine"
        } else if cfg!(target_os = "macos") {
            "This Mac"
        } else {
            "This computer"
        }
        .into();
    }
    if let Some(path) = host.workspace_directory() {
        let name = path.file_name().and_then(|name| name.to_str());
        let parent = path.parent().and_then(|dir| dir.file_name());
        return match (name, parent) {
            (Some("kade"), Some(dir)) => format!("{}/kade", dir.to_string_lossy()),
            (Some(name), _) => name.into(),
            _ => "Local workspace".into(),
        };
    }
    "Remote host".into()
}

pub(crate) fn location(host: &Host) -> String {
    if !host.is_this_computer()
        && let Some(path) = host.workspace_directory()
    {
        return path.display().to_string();
    }
    label(host)
}
