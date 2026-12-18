use super::super::report::Output;
use anyhow::{Context as _, Result, ensure};
use kade_client::pairing::ssh;
use serde::Serialize;
use std::fmt::{self, Display, Formatter};
use std::io::{self, BufRead as _, BufReader, Read as _};
use std::process::{Child, Command, Stdio};
use std::{error, str, thread};

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::cli::server::service) enum Reason {
    MissingExecutable,
    UnsupportedHost,
    InvalidHome,
    UnsafeUploadDirectory,
    UnsafeExecutable,
    WrongArchitecture,
    SystemctlMissing,
    UserManagerUnavailable,
    RemoteStorageFull,
    InvalidUploadMetadata,
    IncompleteUpload,
    UploadDigestMismatch,
    InvalidExecutableVersion,
    IncompatibleProtocol,
    ExistingExecutableConflict,
    InvalidInspection,
    ReleaseRecordInvalid,
    InstalledReleaseChanged,
    ServiceRefused,
    ServiceMustStop,
    WorkspaceMustStop,
    ServiceStartFailed,
    ServiceNotReady,
    SshUnavailable,
    SshTransportFailed,
    SshUnknownHost,
    SshConnectionRefused,
    SshTimeout,
    SshHostKeyFailed,
    SshAuthenticationFailed,
}

impl Display for Reason {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingExecutable => "Kade is missing from the remote PATH. Use server install --binary FILE",
            Self::UnsupportedHost => "Remote service setup requires Linux",
            Self::InvalidHome => "Check that the SSH home directory is absolute, owned by the SSH user, and writable only by its owner",
            Self::UnsafeUploadDirectory => "The Kade upload directory must be owned by the SSH user and have mode 0700",
            Self::UnsafeExecutable => "The Kade upload path must contain a regular executable owned by the SSH user with mode 0700",
            Self::WrongArchitecture => "The Linux host requires a different CPU architecture",
            Self::SystemctlMissing => "The Linux host needs the systemctl command",
            Self::UserManagerUnavailable => "The Linux host needs a running systemd user manager",
            Self::RemoteStorageFull => "The Linux host has no free space for the Kade install",
            Self::InvalidUploadMetadata => "Invalid executable metadata",
            Self::IncompleteUpload => "Incomplete Kade executable transfer or signed release record",
            Self::UploadDigestMismatch => "The transferred executable does not match the local file",
            Self::InvalidExecutableVersion => "The Linux executable must run on this host and match the expected version",
            Self::IncompatibleProtocol => "The Linux executable uses a different workspace protocol",
            Self::ExistingExecutableConflict => "Check the installed Kade executable. Use --replace-binary with the previous Linux build",
            Self::InvalidInspection => "The SSH host returned an invalid release inspection result",
            Self::ReleaseRecordInvalid => "Check the installed executable and its signed release record",
            Self::InstalledReleaseChanged => "The installed release changed after inspection. Repeat the channel install",
            Self::ServiceRefused => "Refusing to change the remote Kade user service. Check the unit and its drop-ins",
            Self::ServiceMustStop => "Stop the Kade user service before replacing the executable",
            Self::WorkspaceMustStop => "Stop the Kade workspace before replacing the executable",
            Self::ServiceStartFailed => "The Kade user service did not start. Check its status with systemctl --user",
            Self::ServiceNotReady => "The Kade user service did not open the workspace. Check the user service log",
            Self::SshUnavailable => "Cannot run OpenSSH. Check the local SSH executable",
            Self::SshTransportFailed => "SSH connection failed. Check the SSH host, host key, and login",
            Self::SshUnknownHost => "SSH could not resolve the host name. Check the destination and DNS",
            Self::SshConnectionRefused => "SSH connection refused. Check the SSH port and server",
            Self::SshTimeout => "SSH timed out. Check the network and SSH server",
            Self::SshHostKeyFailed => "SSH host key verification failed. Check the host key",
            Self::SshAuthenticationFailed => "SSH authentication failed. Check the SSH account and credentials",
        })
    }
}

impl error::Error for Reason {}

impl Reason {
    fn from_remote_line(line: &str) -> Option<Self> {
        let line = line.trim_ascii_start();
        let line = line.strip_prefix("Error: ").unwrap_or(line);
        Some(match line {
            "Kade is missing from the remote PATH. Use server install --binary FILE" => {
                Self::MissingExecutable
            }
            "Remote service setup requires Linux" => Self::UnsupportedHost,
            "SSH service setup requires an absolute home directory"
            | "Kade requires an absolute home directory"
            | "Cannot inspect the SSH home directory"
            | "The SSH home directory must be writable only by its owner"
            | "The SSH home directory must be owned by the SSH user" => Self::InvalidHome,
            "The Kade upload directory must be owned by the SSH user and have mode 0700" => {
                Self::UnsafeUploadDirectory
            }
            "The Kade upload path must contain a regular executable owned by the SSH user with mode 0700" => {
                Self::UnsafeExecutable
            }
            "The Linux host requires a different CPU architecture" => Self::WrongArchitecture,
            "The Linux host needs the systemctl command"
            | "systemctl: not found"
            | "systemctl: command not found" => Self::SystemctlMissing,
            line if line.ends_with(": systemctl: not found")
                || line.ends_with(": systemctl: command not found") =>
            {
                Self::SystemctlMissing
            }
            "The Linux host needs a running systemd user manager" => Self::UserManagerUnavailable,
            "No space left on device" | "No space left on device (os error 28)" => {
                Self::RemoteStorageFull
            }
            line if line.ends_with(": No space left on device")
                || line.ends_with(": No space left on device (os error 28)") =>
            {
                Self::RemoteStorageFull
            }
            "Invalid executable metadata" => Self::InvalidUploadMetadata,
            "Incomplete Kade executable transfer" | "Incomplete signed release record" => {
                Self::IncompleteUpload
            }
            "The transferred executable does not match the local file" => {
                Self::UploadDigestMismatch
            }
            "The Linux executable must run on this host and match the expected version" => {
                Self::InvalidExecutableVersion
            }
            "The Linux executable uses a different workspace protocol"
            | "Cannot read the workspace protocol from the Linux executable" => {
                Self::IncompatibleProtocol
            }
            "A different Kade executable is already installed here. Use --replace-binary with the previous Linux build"
            | "The installed executable does not match --replace-binary" => {
                Self::ExistingExecutableConflict
            }
            "Expected a private signed release record owned by the SSH user"
            | "The installed executable has no signed release record" => Self::ReleaseRecordInvalid,
            "The installed release changed after inspection. Repeat the channel install" => {
                Self::InstalledReleaseChanged
            }
            "Stop the Kade user service before replacing the executable"
            | "Wait for the Kade user service to stop before replacing the executable" => {
                Self::ServiceMustStop
            }
            "Stop the Kade workspace before replacing the executable" => Self::WorkspaceMustStop,
            "The Kade user service did not start" => Self::ServiceStartFailed,
            "The Kade user service did not open the workspace" => Self::ServiceNotReady,
            "The Kade user service is running a different executable" => Self::ServiceRefused,
            line if line.starts_with("Refusing to change kade-workspace.service ")
                || (line.starts_with("Refusing to change ")
                    && line
                        .ends_with("/kade-workspace.service because Kade did not create it")) =>
            {
                Self::ServiceRefused
            }
            line if line.starts_with("systemctl failed (") => {
                let (_, message) = line.split_once("): ")?;
                match message {
                    "Failed to connect to bus: No medium found"
                    | "Failed to connect to bus: No such file or directory"
                    | "Failed to connect to bus: Connection refused" => {
                        Self::UserManagerUnavailable
                    }
                    _ if message.starts_with("Job for kade-workspace.service failed")
                        || message.starts_with("Failed to start kade-workspace.service: ") =>
                    {
                        Self::ServiceStartFailed
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    fn from_ssh_line(line: &str) -> Option<Self> {
        if let Some((_, message)) = line
            .strip_prefix("ssh: connect to host ")
            .and_then(|target| target.rsplit_once(": "))
        {
            return match message {
                "Connection refused" => Some(Self::SshConnectionRefused),
                "Connection timed out" | "Operation timed out" => Some(Self::SshTimeout),
                _ => None,
            };
        }
        Some(match line {
            "Host key verification failed." => Self::SshHostKeyFailed,
            line if line.starts_with("ssh: Could not resolve hostname ") => Self::SshUnknownHost,
            "Connection timed out during banner exchange" => Self::SshTimeout,
            line if line.starts_with("Connection to ") && line.ends_with(" timed out") => {
                Self::SshTimeout
            }
            line if line.ends_with(").")
                && line
                    .split_once(": Permission denied (")
                    .is_some_and(|(login, _)| {
                        login.contains('@') && !login.contains(char::is_whitespace)
                    }) =>
            {
                Self::SshAuthenticationFailed
            }
            _ => return None,
        })
    }

    pub(super) const fn from_pairing(error: &kade_client::Error) -> Option<Self> {
        match error {
            kade_client::Error::Ssh(ssh::Error::Start(_)) => Some(Self::SshUnavailable),
            kade_client::Error::Ssh(ssh::Error::Missing) => Some(Self::MissingExecutable),
            kade_client::Error::Ssh(ssh::Error::Login) => Some(Self::SshTransportFailed),
            kade_client::Error::Ssh(ssh::Error::Timeout) => Some(Self::SshTimeout),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum RemoteOperation {
    Service,
    Inspect,
    Upload,
    Publisher,
}

impl RemoteOperation {
    const fn failure(self) -> &'static str {
        match self {
            Self::Service => "SSH service setup failed",
            Self::Inspect => "Cannot check the SSH host",
            Self::Upload => "SSH executable installation failed",
            Self::Publisher => {
                "The workspace service is installed. Could not enable the workspace publisher"
            }
        }
    }
}

pub(super) fn run<T>(
    command: &mut Command,
    output: Output,
    operation: RemoteOperation,
    exchange: impl FnOnce(&mut Child) -> Result<T>,
) -> Result<T> {
    if matches!(output, Output::Json) {
        command.stderr(Stdio::piped());
    }
    let mut child = match output {
        Output::Human => command.spawn().context("Cannot run OpenSSH")?,
        Output::Json => command.spawn().context(Reason::SshUnavailable)?,
    };
    let stderr = child.stderr.take();

    thread::scope(|scope| {
        let reader = stderr.map(|stderr| scope.spawn(|| Causes::read(stderr)));
        let exchanged = exchange(&mut child);
        let status = child.wait().context("Cannot wait for OpenSSH")?;
        if let Some(reader) = reader {
            let causes = reader.join().expect("read SSH diagnostics");
            let reason = match status.code() {
                Some(0) | None => None,
                Some(255) => causes.ssh.or(Some(Reason::SshTransportFailed)),
                Some(_) => causes.remote,
            };
            if let Some(reason) = reason {
                return Err(reason.into());
            }
        }
        ensure!(status.success(), "{} ({status})", operation.failure());
        exchanged
    })
}

#[derive(Default)]
struct Causes {
    ssh: Option<Reason>,
    remote: Option<Reason>,
}

impl Causes {
    fn read(stderr: impl io::Read) -> Self {
        const MAX_LINE: usize = 2048;
        let mut reader = BufReader::new(stderr);
        let mut bytes = Vec::with_capacity(MAX_LINE);
        let mut causes = Self::default();
        loop {
            bytes.clear();
            let Ok(length) = (&mut reader)
                .take(MAX_LINE as u64)
                .read_until(b'\n', &mut bytes)
            else {
                break;
            };
            if length == 0 {
                break;
            }
            if length == MAX_LINE && !bytes.ends_with(b"\n") {
                if reader.skip_until(b'\n').is_err() {
                    break;
                }
                continue;
            }
            if let Ok(line) = str::from_utf8(&bytes) {
                let line = line.trim_end_matches(['\r', '\n']);
                causes.ssh = causes.ssh.or_else(|| Reason::from_ssh_line(line));
                causes.remote = causes.remote.or_else(|| Reason::from_remote_line(line));
            }
        }
        causes
    }
}
