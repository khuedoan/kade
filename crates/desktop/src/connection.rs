//! Start the local services shipped with the desktop.

#[cfg(not(any(target_os = "ios", target_os = "android")))]
use anyhow::Context as _;
use anyhow::Result;
pub use kade_client::host::Host;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::{env, io, thread};

/// The `kade` program that belongs to this build.
pub(crate) fn cli() -> io::Result<&'static Path> {
    static CLI: LazyLock<io::Result<PathBuf>> = LazyLock::new(|| resolve_cli(&env::current_exe()?));
    CLI.as_deref()
        .map_err(|error| io::Error::new(error.kind(), error.to_string()))
}

fn resolve_cli(desktop: &Path) -> io::Result<PathBuf> {
    let executable = desktop.canonicalize()?;
    let cli = if let Some(bin) = executable.parent()
        && bin.ends_with("Contents/MacOS")
    {
        bin.with_file_name("Helpers").join("kade").canonicalize()?
    } else {
        let sibling = executable.with_file_name("kade");
        match sibling.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => sibling,
            Err(error) => return Err(error),
        }
    };
    if cli == executable {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The CLI path points to the desktop",
        ));
    }
    Ok(cli)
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

#[cfg(test)]
mod tests {
    use super::resolve_cli;
    use std::{fs, io};

    #[test]
    fn an_incomplete_bundle_never_starts_the_desktop_as_its_cli() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let contents = directory.path().canonicalize()?.join("Kade.app/Contents");
        fs::create_dir_all(contents.join("MacOS"))?;
        let desktop = contents.join("MacOS/Kade");
        fs::write(&desktop, "desktop")?;
        let result = resolve_cli(&desktop);
        assert_eq!(
            result.err().map(|e| e.kind()),
            Some(io::ErrorKind::NotFound)
        );
        fs::create_dir(contents.join("Helpers"))?;
        symlink(&desktop, contents.join("Helpers/kade"))?;
        let result = resolve_cli(&desktop);
        assert_eq!(
            result.err().map(|e| e.kind()),
            Some(io::ErrorKind::InvalidData)
        );
        Ok(())
    }

    #[test]
    fn a_standalone_desktop_uses_its_sibling_cli() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let bin = directory.path().canonicalize()?;
        let desktop = bin.join("kade-desktop");
        fs::write(&desktop, [])?;
        let cli = bin.join("kade");
        let resolved = resolve_cli(&desktop)?;
        assert_eq!(resolved, cli);

        fs::write(cli, "developer CLI")?;
        assert_eq!(fs::read_to_string(resolved)?, "developer CLI");
        Ok(())
    }
}
