//! Start and stop one workspace selected by its machine-local socket.

use super::DiagnosticStream;
use anyhow::{Context as _, Result, bail, ensure};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{read_probe, write_probe};
use kade_protocol::update::{ConfigReload, ReloadTarget, Reply, Request, SOCKET};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};

const START_TIMEOUT: Duration = Duration::from_secs(10);

pub(in crate::cli) struct Workspace {
    socket: PathBuf,
    directory: PathBuf,
}

impl Workspace {
    pub(in crate::cli) fn try_new(socket: PathBuf) -> Result<Self> {
        let directory = socket.parent().context("Missing workspace directory")?;
        ensure!(
            directory.is_absolute(),
            "KADE_SOCKET must be an absolute path"
        );
        ensure!(
            socket.file_name().is_some_and(|name| name != SOCKET),
            "Invalid workspace socket name"
        );
        let directory = directory.to_owned();
        Ok(Self { socket, directory })
    }

    pub(super) fn start(&self) -> Result<()> {
        kade_paths::private_directory(&self.directory)?;
        let _operation = kade_paths::wait_for_lock(&self.directory.join("lifecycle.lock"))?;
        let deadline = Instant::now() + START_TIMEOUT;
        if self.ready(deadline)? {
            println!("Kade is already running");
            return Ok(());
        }

        let log = self.directory.join("host.log");
        kade_paths::replace_private(&log, |_| Ok(()))?;
        let output = kade_paths::create_private(&log)?;
        let mut command = Command::new(env::current_exe()?);
        command
            .args(["host", "--detach"])
            .env("KADE_SOCKET", &self.socket);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(output)
            .spawn()
            .context("Cannot start the Kade host")?;
        loop {
            if self.ready(deadline)? {
                println!("Started Kade");
                return Ok(());
            }
            if let Some(status) = child.try_wait()?
                && !self.starting()?
            {
                bail!("Kade exited with {status}. See {}", log.display());
            }
            ensure!(
                Instant::now() < deadline,
                "Timed out starting Kade. See {}",
                log.display()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn starting(&self) -> io::Result<bool> {
        match kade_paths::lock(&self.directory.join("lock")) {
            Ok(_) => Ok(false),
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(true),
            Err(error) => Err(error),
        }
    }

    pub(super) fn ready(&self, deadline: Instant) -> Result<bool> {
        let Some(mut stream) = connect(&self.socket, deadline)? else {
            return Ok(false);
        };
        write_probe(&mut stream).context("Cannot verify the local workspace")?;
        read_probe(&mut stream).context("Cannot verify the local workspace")?;
        Ok(true)
    }

    pub(super) fn stop(&self, if_idle: bool) -> Result<()> {
        match kade_paths::check_private_directory(&self.directory) {
            Ok(_) => (),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                println!("Kade is already stopped");
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
        let _operation = kade_paths::wait_for_lock(&self.directory.join("lifecycle.lock"))?;
        let deadline = Instant::now() + START_TIMEOUT;
        let Some(control) = connect(&self.directory.join(SOCKET), deadline)? else {
            ensure!(
                !self.ready(deadline)?,
                "The running host has no private management socket"
            );
            println!("Kade is already stopped");
            return Ok(());
        };

        let request = Request::Stop {
            socket_name: self.socket_name()?,
            if_idle,
        };
        match exchange(control, &request)? {
            Reply::Stopped => println!("Stopped Kade"),
            Reply::Busy(_) => bail!("Kade has work or connected clients"),
            Reply::Failed => {
                bail!(
                    "The host could not save or does not own the selected workspace. Check the socket and retry after pending edits finish"
                )
            }
            Reply::Current | Reply::Config(_) => bail!("The host did not stop"),
        }
        Ok(())
    }

    pub(in crate::cli) fn reload(&self) -> Result<ConfigReload> {
        kade_paths::check_private_directory(&self.directory)?;
        let deadline = Instant::now() + START_TIMEOUT;
        let control = connect(&self.directory.join(SOCKET), deadline)?
            .context("No Kade host is running on the selected local socket")?;
        let request = Request::ReloadConfig(ReloadTarget {
            protocol: WORKSPACE_PROTOCOL,
            socket_name: self.socket_name()?,
        });
        match exchange(control, &request)? {
            Reply::Config(report) => Ok(report),
            _ => bail!("Cannot reload. Check the host version and the selected workspace socket"),
        }
    }

    fn socket_name(&self) -> Result<Vec<u8>> {
        let name = self.socket.file_name().context("Missing socket name")?;
        Ok(name.as_encoded_bytes().to_vec())
    }
}

fn exchange(mut control: DiagnosticStream, request: &Request) -> Result<Reply> {
    control.write_all(&serde_json::to_vec(request)?)?;
    control.stream.shutdown(Shutdown::Write)?;

    let mut reply = Vec::new();
    control.take(1024).read_to_end(&mut reply)?;
    serde_json::from_slice(&reply).context("Invalid reply from the host management socket")
}

fn connect(path: &Path, deadline: Instant) -> Result<Option<DiagnosticStream>> {
    match DiagnosticStream::connect(path, deadline) {
        Ok(stream) => Ok(Some(stream)),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error).with_context(|| format!("Cannot connect to {}", path.display())),
    }
}
