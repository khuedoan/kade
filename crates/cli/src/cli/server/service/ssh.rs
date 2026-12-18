//! Apply the Linux user service operation with OpenSSH.

mod binary;
mod channel;
mod diagnostic;

pub(super) use diagnostic::Reason;

use super::report::{ConfirmationError, Output, Progress, Stage, Warning};
use super::{Change, Confirmation, Startup, WriteDirectories};
use anyhow::{Context as _, Result, ensure};
use binary::{Binary, UploadPolicy};
use diagnostic::RemoteOperation;
use kade_client::connection::hosts::HostLabel;
use kade_client::connection::{ClientPool, ConnectHost};
use kade_client::pairing::ssh;
use kade_release::{Channel, Digest};
use kade_transport::policy::{DevicePolicy, Feature};
use std::io::{self, IsTerminal as _, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::str::FromStr;

const REMOTE: &str = r#"
[ "$(uname -s)" = Linux ] || fail 'Remote service setup requires Linux'
case "${HOME:-}" in
    /*) ;;
    *) fail 'SSH service setup requires an absolute home directory' ;;
esac
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
unset KADE_SOCKET KADE_SERVER
require_systemctl() {
    command -v systemctl >/dev/null || fail 'The Linux host needs the systemctl command'
}
"#;

const MANAGED_BINARY: &str = "check_home
check_directory
check_binary
";

const EXISTING_BINARY: &str = "use_existing_binary || fail 'Kade is missing from the remote PATH. Use server install --binary FILE'";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Destination(String);

pub(super) struct Upload {
    binary: Binary,
    previous: Option<Digest>,
}

impl Upload {
    pub(super) fn open(path: &Path, previous: Option<&Path>) -> Result<Self> {
        let binary = Binary::open(path)?;
        let previous = previous
            .map(|path| Binary::open(path).map(|binary| binary.fingerprint))
            .transpose()?;
        Ok(Self { binary, previous })
    }
}

pub(super) enum Operation {
    Install(InstallSource),
    Uninstall,
}

pub(super) enum InstallSource {
    Existing,
    Upload(Upload),
    Channel(Channel),
}

impl Operation {
    pub(super) const fn change(&self) -> Change {
        match self {
            Self::Install(_) => Change::Install,
            Self::Uninstall => Change::Uninstall,
        }
    }
}

impl FromStr for Destination {
    type Err = anyhow::Error;

    fn from_str(input: &str) -> Result<Self> {
        ensure!(
            input.starts_with("ssh://"),
            "Use an ssh:// URI for a remote service"
        );
        ssh::destination(input)?;
        Ok(Self(input.to_owned()))
    }
}

impl Destination {
    pub(super) fn apply(
        &self,
        operation: Operation,
        startup: Startup,
        confirmation: Confirmation,
        progress: &mut Progress,
    ) -> Result<()> {
        DevicePolicy::load()?.require(Feature::RemoteAccess)?;
        let change = operation.change();
        match operation {
            Operation::Install(InstallSource::Channel(channel)) => {
                self.apply_channel(channel, startup, confirmation, progress)
            }
            Operation::Install(InstallSource::Upload(upload)) => {
                self.apply_upload(upload, startup, confirmation, progress)
            }
            Operation::Install(InstallSource::Existing) | Operation::Uninstall => progress
                .step(Stage::InstallStartup, |output| {
                    self.apply_service(change, startup, confirmation, EXISTING_BINARY, output)
                }),
        }?;
        if matches!((change, startup), (Change::Install, Startup::AtBoot)) {
            progress.warn(Warning::RemoteAccountLingeringUnverified);
        }
        Ok(())
    }

    fn apply_upload(
        &self,
        upload: Upload,
        startup: Startup,
        confirmation: Confirmation,
        progress: &mut Progress,
    ) -> Result<()> {
        let script = include_str!("ssh/upload.sh");
        let previous = upload.previous;
        let stage = if previous.is_some() {
            Stage::InstallStartup
        } else {
            Stage::UploadExecutable
        };
        progress.step(stage, |output| {
            self.confirm(
                confirmation,
                output,
                "Upload and verify the Kade executable. Install it at ~/.kade-ssh/kade with mode 0700",
                "",
            )?;

            if let Some(previous) = previous {
                self.confirm(
                    confirmation,
                    output,
                    &format!(
                        "Replace the matching installed executable and start the Kade user service only if the workspace is stopped. {}",
                        startup.linger_description()
                    ),
                    "",
                )?;
                return upload.binary.send(
                    self.command(&format!("{REMOTE}set --{}\n{script}", startup.ssh_arg()), output),
                    output,
                    UploadPolicy::Replace(previous),
                );
            }

            upload.binary.send(
                self.command(&format!("{REMOTE}{script}"), output),
                output,
                UploadPolicy::Create,
            )
        })?;
        if previous.is_none() {
            progress.step(Stage::InstallStartup, |output| {
                self.apply_service(
                    Change::Install,
                    startup,
                    confirmation,
                    MANAGED_BINARY,
                    output,
                )
            })?;
        }
        Ok(())
    }

    pub(super) fn remember(
        self,
        label: HostLabel,
        writes: WriteDirectories,
        confirmation: Confirmation,
        progress: &mut Progress,
    ) -> Result<()> {
        let (grant_notice, grant_args) = match writes {
            WriteDirectories::Keep => (String::new(), String::new()),
            WriteDirectories::Replace(directories) if directories.is_empty() => (
                " Remove all named upload grants from the publisher.".to_owned(),
                " --clear-write-dirs".to_owned(),
            ),
            WriteDirectories::Replace(directories) => {
                let paths: Vec<_> = directories.iter().map(|location| {
                    let (_, path) = location.argument();
                    match location {
                        super::WriteLocation::Directory(_) => path.to_owned(),
                        super::WriteLocation::Tree(_) => format!("{path} and its owned subdirectories"),
                        super::WriteLocation::GroupTree(_) => format!("{path} and its owned subdirectories, including paths writable by a group that the account belongs to"),
                    }
                }).collect();
                let notice = format!(
                    " Replace the named upload grants with {paths:?}. Every device that the publisher authorizes can upload to these directories."
                );
                let mut args = String::new();
                for directory in directories {
                    let (flag, path) = directory.argument();
                    args.push(' ');
                    args.push_str(flag);
                    args.push_str(" '");
                    args.push_str(&path.replace('\'', "'\\''"));
                    args.push('\'');
                }
                (notice, args)
            }
        };
        progress.step(Stage::EnablePublisher, |output| {
            self.confirm(
                confirmation,
                output,
                "Start the workspace publisher whenever the workspace starts. Publish the host route through Iroh public discovery. Allow previously paired devices to reconnect. Grant this device persistent access to the workspace and its shells.",
                &format!(
                    " Save the host as {:?} with its network addresses for the current account on this computer.{grant_notice}",
                    label.as_str(),
                ),
            )
            .context("The service is installed. Host pairing was canceled")?;
            let remote = format!(
                "{REMOTE}{EXISTING_BINARY}\n\
                if \"$binary\" server install-stage --help >/dev/null 2>&1; then\n\
                    exec \"$binary\" server install-stage publisher{grant_args}\n\
                fi\n\
                exec \"$binary\" server install --enable-workspace-publisher{grant_args}"
            );
            diagnostic::run(
                self.command(&remote, output).stdin(Stdio::null()),
                output,
                RemoteOperation::Publisher,
                |_| Ok(()),
            )
        })?;
        let label = progress.step(Stage::SaveHost, |output| {
            let pool = ClientPool::default();
            let connected = pool
                .connect_host(
                    ConnectHost::Ssh {
                        input: self.0,
                        label: Some(label),
                        diagnostics: match output {
                            Output::Human => ssh::Diagnostics::Inherit,
                            Output::Json => ssh::Diagnostics::Suppress,
                        },
                    },
                    None,
                )
                .map_err(|error| {
                    let reason = if matches!(output, Output::Json) {
                        Reason::from_pairing(&error)
                    } else {
                        None
                    };
                    match reason {
                        Some(reason) => anyhow::Error::new(error).context(reason),
                        None => error.into(),
                    }
                })
                .context("The service is installed. Could not pair with the host")?;
            let label = connected
                .name
                .context("The device has workspace access. Could not save the host")?;
            if matches!(output, Output::Human) {
                println!("Saved host {label:?} for this account");
            }
            Ok(label)
        })?;
        progress.save_label(label);
        Ok(())
    }

    fn apply_service(
        &self,
        change: Change,
        startup: Startup,
        confirmation: Confirmation,
        source: &str,
        output: Output,
    ) -> Result<()> {
        let (operation, check_manager) = match change {
            Change::Install => {
                self.confirm(
                    confirmation,
                    output,
                    &format!(
                        "Install and start the Kade user service. {}",
                        startup.linger_description()
                    ),
                    "",
                )?;
                ("install", "require_systemctl\n")
            }
            Change::Uninstall => {
                self.confirm(
                    confirmation,
                    output,
                    "Stop and remove the Kade user service",
                    "",
                )?;
                ("uninstall", "")
            }
        };
        let remote = format!(
            "{REMOTE}{source}\n{check_manager}exec \"$binary\" server {operation}{}",
            startup.ssh_arg()
        );
        diagnostic::run(
            self.command(&remote, output).stdin(Stdio::null()),
            output,
            RemoteOperation::Service,
            |_| Ok(()),
        )
    }

    fn command(&self, remote: &str, output: Output) -> Command {
        let mut command = Command::new("ssh");
        let locale = if matches!(output, Output::Json) {
            "export LC_ALL=C\n"
        } else {
            ""
        };
        command
            .args([
                "-T",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ForwardX11=no",
                "-o",
                "ControlPath=none",
                "-o",
                "ConnectTimeout=15",
                "--",
            ])
            .arg(&self.0)
            .arg(format!("{}{locale}{remote}", ssh::REMOTE_EXECUTABLE));
        if matches!(output, Output::Json) {
            command.stdout(Stdio::null());
        }
        command
    }

    fn confirm(
        &self,
        confirmation: Confirmation,
        output: Output,
        description: &str,
        details: &str,
    ) -> Result<()> {
        let stdin = io::stdin();
        let prompt = matches!(confirmation, Confirmation::Prompt);
        let interactive = prompt && stdin.is_terminal();
        if matches!(output, Output::Human) || interactive {
            eprintln!("{}: {description}{details}", self.0);
        } else {
            eprintln!("{description}");
        }
        if prompt {
            if !interactive {
                return Err(ConfirmationError::Required.into());
            }
            eprint!("Continue? [y/N] ");
            io::stderr().flush()?;
            let mut reply = String::new();
            stdin.read_line(&mut reply)?;
            if !matches!(reply.trim(), "y" | "Y" | "yes" | "YES") {
                return Err(ConfirmationError::Declined.into());
            }
        }
        Ok(())
    }
}

impl Startup {
    const fn ssh_arg(self) -> &'static str {
        match self {
            Self::AtBoot => "",
            Self::AtSignIn => " --user",
        }
    }

    const fn linger_description(self) -> &'static str {
        match self {
            Self::AtBoot => "Try to enable account lingering",
            Self::AtSignIn => "Skip the account lingering change",
        }
    }
}
