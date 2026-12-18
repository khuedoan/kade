//! Install workspace startup for the current account.

#[cfg(target_os = "macos")]
mod launchd;
mod report;
mod signed;
mod ssh;
#[cfg(target_os = "linux")]
mod stage;
#[cfg(target_os = "linux")]
mod systemd;

#[cfg(target_os = "linux")]
pub(crate) use stage::{InstallStage, translate_legacy_install_args};

use crate::cli::{Selector, require_local};
use anyhow::{Context as _, Result, ensure};
use kade_client::connection::hosts::HostLabel;
use kade_release::Channel;
use kade_transport::policy::{DevicePolicy, Feature};
use report::{LocalError, Manager, Method, Output, Progress, Request, Stage, Target};
use serde::Serialize;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(clap::Args, PartialEq, Eq)]
pub(crate) struct InstallOptions {
    #[command(flatten)]
    options: Options,
    /// Install a signed Linux release from stable, preview, or snapshot.
    #[arg(
        long,
        requires = "destination",
        conflicts_with = "binary",
        value_name = "CHANNEL"
    )]
    channel: Option<Channel>,
    /// Upload a trusted Linux Kade executable from this computer.
    #[arg(long, requires = "destination", value_name = "FILE")]
    binary: Option<PathBuf>,
    /// Replace an uploaded executable whose bytes match this previous Linux build.
    #[arg(long, requires = "binary", value_name = "FILE")]
    replace_binary: Option<PathBuf>,
    /// Enable remote workspace startup, grant this device access, and save the host as LABEL.
    #[arg(long, requires = "destination", value_name = "LABEL")]
    label: Option<HostLabel>,
    #[command(flatten)]
    grants: WriteDirectoryOptions,
    /// Report the installation result as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, PartialEq, Eq)]
pub(crate) struct WriteDirectoryOptions {
    /// Set the named upload directories on the SSH host. Use with --label.
    /// Repeat for each absolute directory path to grant.
    #[arg(long, value_name = "DIR")]
    write_dir: Vec<WriteDirectory>,
    /// Allow uploads below each owned directory on the SSH host. Use with --label.
    #[arg(long, value_name = "DIR")]
    write_tree: Vec<WriteDirectory>,
    /// Also accept owned paths writable by one of the SSH account's groups.
    #[arg(long, value_name = "DIR")]
    write_group_tree: Vec<WriteDirectory>,
    /// Remove all named upload grants from the SSH host. Use with --label.
    #[arg(long, conflicts_with_all = ["write_dir", "write_tree", "write_group_tree"])]
    clear_write_dirs: bool,
}

impl WriteDirectoryOptions {
    fn into_directories(self) -> WriteDirectories {
        let locations: Vec<_> = self
            .write_dir
            .into_iter()
            .map(WriteLocation::Directory)
            .chain(self.write_tree.into_iter().map(WriteLocation::Tree))
            .chain(
                self.write_group_tree
                    .into_iter()
                    .map(WriteLocation::GroupTree),
            )
            .collect();
        if self.clear_write_dirs || !locations.is_empty() {
            WriteDirectories::Replace(locations)
        } else {
            WriteDirectories::Keep
        }
    }
}

#[derive(clap::Args, PartialEq, Eq)]
pub(crate) struct Options {
    /// Set up startup on Linux through this SSH URI.
    destination: Option<ssh::Destination>,
    /// Skip account lingering on Linux.
    #[arg(long)]
    user: bool,
    /// Confirm all SSH setup steps without prompting.
    #[arg(long, requires = "destination")]
    yes: bool,
}

#[derive(Clone, Copy)]
enum Change {
    Install,
    Uninstall,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Startup {
    AtBoot,
    AtSignIn,
}

#[derive(Clone, Copy)]
enum Confirmation {
    Prompt,
    Approved,
}

#[derive(Clone, PartialEq, Eq)]
struct WriteDirectory(String);

impl FromStr for WriteDirectory {
    type Err = anyhow::Error;

    fn from_str(path: &str) -> Result<Self> {
        ensure!(
            path.starts_with('/') && !path.chars().any(char::is_control),
            "Use an absolute Linux directory path without control characters"
        );
        Ok(Self(path.to_owned()))
    }
}

enum WriteLocation {
    Directory(WriteDirectory),
    Tree(WriteDirectory),
    GroupTree(WriteDirectory),
}

impl WriteLocation {
    fn argument(&self) -> (&'static str, &str) {
        match self {
            Self::Directory(path) => ("--write-dir", &path.0),
            Self::Tree(path) => ("--write-tree", &path.0),
            Self::GroupTree(path) => ("--write-group-tree", &path.0),
        }
    }
}

enum WriteDirectories {
    Keep,
    Replace(Vec<WriteLocation>),
}

impl InstallOptions {
    pub(super) fn run(self, server: Option<Selector>) -> Result<()> {
        let startup = self.options.startup();
        let (target, manager, method, startup_requested) = if self.options.destination.is_none() {
            #[cfg(target_os = "linux")]
            let (manager, startup) = (Manager::Systemd, startup);
            #[cfg(target_os = "macos")]
            let (manager, startup) = (Manager::Launchd, Startup::AtSignIn);
            (Target::Local, manager, Method::Local, startup)
        } else {
            let method = match (&self.channel, &self.binary, &self.replace_binary) {
                (Some(_), _, _) => Method::Channel,
                (None, Some(_), Some(_)) => Method::Replace,
                (None, Some(_), None) => Method::Upload,
                _ => Method::Existing,
            };
            (Target::Ssh, Manager::Systemd, method, startup)
        };
        let output = if self.json {
            Output::Json
        } else {
            Output::Human
        };
        let request = Request {
            target,
            manager,
            method,
            startup_requested,
            channel: self.channel,
        };
        let mut progress = Progress::new(output);
        let result = self.install(server, &mut progress);
        progress.finish(request, result)
    }

    fn install(self, server: Option<Selector>, progress: &mut Progress) -> Result<()> {
        Selector::selected(server)
            .and_then(|server| require_local(server.as_ref(), "server"))
            .context(LocalError::WorkspaceSelector)?;
        let writes = self.grants.into_directories();
        ensure!(
            matches!(writes, WriteDirectories::Keep) || self.label.is_some(),
            LocalError::WriteDirectoryLabel
        );
        if self.label.is_some() {
            DevicePolicy::load()?.require(Feature::Pairing)?;
        }
        let source = match (self.channel, self.binary.as_deref()) {
            (Some(channel), _) => ssh::InstallSource::Channel(channel),
            (None, Some(path)) => progress.step(Stage::ReadExecutable, |_| {
                ssh::Upload::open(path, self.replace_binary.as_deref())
                    .map(ssh::InstallSource::Upload)
            })?,
            (None, None) => ssh::InstallSource::Existing,
        };
        self.options
            .apply(ssh::Operation::Install(source), progress)?;
        let confirmation = self.options.confirmation();
        if let (Some(destination), Some(label)) = (self.options.destination, self.label) {
            destination.remember(label, writes, confirmation, progress)?;
        }
        Ok(())
    }
}

impl Startup {
    const fn new(user: bool) -> Self {
        if user { Self::AtSignIn } else { Self::AtBoot }
    }
}

impl Options {
    pub(super) fn uninstall(self) -> Result<()> {
        self.apply(ssh::Operation::Uninstall, &mut Progress::new(Output::Human))
    }

    fn apply(&self, operation: ssh::Operation, progress: &mut Progress) -> Result<()> {
        if let Some(destination) = &self.destination {
            return destination.apply(operation, self.startup(), self.confirmation(), progress);
        }

        Self::check_workspace()?;
        let change = operation.change();

        #[cfg(target_os = "linux")]
        if let Some(warning) = progress.step(Stage::InstallStartup, |output| {
            systemd::apply(change, self.startup(), output)
        })? {
            progress.warn(warning);
        }
        #[cfg(target_os = "macos")]
        progress.step(Stage::InstallStartup, |_| launchd::apply(change))?;

        if matches!(progress.output(), Output::Human) {
            match change {
                Change::Install => println!("Installed Kade startup for this account"),
                Change::Uninstall => println!("Removed Kade startup for this account"),
            }
        }
        Ok(())
    }

    const fn startup(&self) -> Startup {
        Startup::new(self.user)
    }

    const fn confirmation(&self) -> Confirmation {
        if self.yes {
            Confirmation::Approved
        } else {
            Confirmation::Prompt
        }
    }

    fn check_workspace() -> Result<()> {
        use anyhow::{Context as _, ensure};
        use std::env;
        use std::path::Path;

        if let Some(socket) = env::var_os("KADE_SOCKET").filter(|path| !path.is_empty()) {
            let default = kade_paths::workspace_dir().context("No default workspace")?;
            let default = kade_paths::canonicalize(&default)?.join("tty.sock");
            ensure!(
                default == Path::new(&socket),
                "Service setup applies to the default workspace. Unset KADE_SOCKET"
            );
        }
        Ok(())
    }
}

mod file {
    use anyhow::{Context as _, Result, ensure};
    use std::env;
    use std::fs::File;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub(super) struct Definition {
        pub(super) path: PathBuf,
        marker: &'static str,
    }

    impl Definition {
        const MAX_BYTES: u64 = 32 * 1024;

        pub(super) const fn new(path: PathBuf, marker: &'static str) -> Self {
            Self { path, marker }
        }

        pub(super) fn read(&self) -> Result<Option<String>> {
            let contents = self.contents()?;
            ensure!(
                contents.as_deref().is_none_or(|text| self.owns(text)),
                "Refusing to change {} because Kade did not create it",
                self.path.display()
            );
            Ok(contents)
        }

        pub(super) fn contents(&self) -> Result<Option<String>> {
            Ok(kade_paths::read_private(&self.path, Self::MAX_BYTES)
                .with_context(|| format!("Cannot read {}", self.path.display()))?
                .map(String::from_utf8)
                .transpose()?)
        }

        pub(super) fn owns(&self, text: &str) -> bool {
            text.lines().any(|line| line == self.marker)
        }

        pub(super) fn write(&self, before: Option<&str>, after: &str) -> Result<()> {
            ensure!(
                after.len() as u64 <= Self::MAX_BYTES,
                "Service definition is too large for {}",
                self.path.display()
            );
            if before == Some(after) {
                return Ok(());
            }
            if before.is_some() {
                kade_paths::replace_private(&self.path, |writer| {
                    writer.write_all(after.as_bytes())
                })?;
            } else {
                kade_paths::install_private(&self.path, after.as_bytes())?;
            }
            Ok(())
        }
    }

    pub(super) fn lock() -> Result<File> {
        let state = kade_paths::state()?;
        kade_paths::private_directory(&state)?;
        Ok(kade_paths::wait_for_lock(&state.join("service.lock"))?)
    }

    pub(super) fn path_text(path: &Path) -> Result<&str> {
        let text = path.to_str().context("A service path is not UTF-8")?;
        ensure!(!text.chars().any(char::is_control), "Invalid service path");
        Ok(text)
    }

    pub(super) fn xdg_overrides() -> impl Iterator<Item = (&'static str, PathBuf)> {
        ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME"]
            .into_iter()
            .filter_map(|key| {
                let path = PathBuf::from(env::var_os(key)?);
                path.is_absolute().then_some((key, path))
            })
    }

    pub(super) fn output(command: &mut Command) -> Result<String> {
        let program = command.get_program().to_string_lossy().into_owned();
        let output = command
            .output()
            .with_context(|| format!("Cannot run {program}"))?;
        ensure!(
            output.status.success(),
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(String::from_utf8(output.stdout)?)
    }
}
