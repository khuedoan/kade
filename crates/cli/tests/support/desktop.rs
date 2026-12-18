//! A real desktop server with a unique socket and no saved state.

use anyhow::{Result, ensure};
use kade_client::api;
use kade_transport::local::{self, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub(super) struct Server {
    process: Child,
    _root: TempDir,
    pub(super) socket: PathBuf,
}

impl Server {
    pub(super) fn start() -> Result<Self> {
        Self::in_directory("run")
    }

    pub(super) fn in_directory(directory: &str) -> Result<Self> {
        let root = tempfile::tempdir_in("/tmp")?;
        let socket = root.path().join(directory).join("tty.sock");
        let process = Command::new(env!("CARGO_BIN_EXE_kade"))
            .args(["host", "--desktop"])
            .current_dir(root.path())
            .env("SHELL", "/bin/sh")
            .env("ENV", "/dev/null")
            .env("KADE_SOCKET", &socket)
            .env("KADE_RESUME", "0")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path())
            .spawn()?;
        let mut server = Self {
            process,
            _root: root,
            socket,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match server.connect() {
                Ok(stream) => {
                    api::probe(&mut &stream, &mut &stream)?;
                    return Ok(server);
                }
                Err(error) if Instant::now() >= deadline => return Err(error),
                Err(_) => {
                    ensure!(
                        server.process.try_wait()?.is_none(),
                        "Server stopped at startup"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    pub(super) fn connect(&self) -> Result<UnixStream> {
        let stream = local::connect(&self.socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        Ok(stream)
    }

    pub(super) fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kade"));
        cmd.env("KADE_SOCKET", &self.socket);
        cmd
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.process.kill());
        drop(self.process.wait());
    }
}
