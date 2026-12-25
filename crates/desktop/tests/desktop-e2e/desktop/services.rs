use super::Rig;
use crate::fixture::{self, Process};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::terminal::Activity;
use nix::unistd::Pid;
use serde_json::Value;
use std::path::PathBuf;
use std::{env, fs};

use super::interaction;

pub(super) struct Services {
    libexec: PathBuf,
    _provider: Process,
    _bus: Process,
}

impl Services {
    pub(super) fn start(rig: &mut Rig) -> Result<Self> {
        let socket = rig.path("bus");
        let atspi = PathBuf::from(env::var("KADE_TEST_ATSPI")?);
        let config = env::var("KADE_TEST_DBUS_CONFIG")?;
        let address = format!("unix:path={}", socket.display());

        let mut bus = Process::spawn(
            rig.display
                .cmd("dbus-daemon")
                .env("XDG_DATA_DIRS", atspi.join("../share"))
                .arg(format!("--config-file={config}"))
                .args(["--nofork", "--nopidfile", "--nosyslog"])
                .arg(format!("--address={address}")),
        )?;
        fixture::until("the private D-Bus socket", || {
            ensure!(bus.0.try_wait()?.is_none(), "Private D-Bus daemon stopped");
            Ok(super::is_socket(&socket))
        })?;
        fixture::set(&mut rig.display.env, "DBUS_SESSION_BUS_ADDRESS", address);

        let mut services = Process::spawn(
            rig.display
                .cmd("python3")
                .args(["-c", include_str!("services.py")])
                .arg(rig.root.path()),
        )?;
        fixture::until("the private desktop services", || {
            ensure!(services.0.try_wait()?.is_none(), "D-Bus fixture stopped");
            Ok(rig.path("ready").exists())
        })?;

        Ok(Self {
            libexec: atspi,
            _provider: services,
            _bus: bus,
        })
    }
}

impl Rig {
    pub(super) fn enable_accessibility(&mut self) -> Result<(Process, Services)> {
        let services = Services::start(self)?;
        self.accessible(&[])?;

        // A private bus has no user systemd instance to start the registry.
        let registry =
            Process::spawn(&mut self.display.cmd(services.libexec.join("at-spi2-registryd")))?;
        Ok((registry, services))
    }
}
