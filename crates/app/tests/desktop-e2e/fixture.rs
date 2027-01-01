use anyhow::{Context as _, Result, ensure};
use nix::poll::{self, PollFd, PollFlags};
use nix::sys::signal::{self, Signal};
use nix::unistd::Pid;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

pub(crate) type Env = BTreeMap<OsString, OsString>;
pub(crate) const WAIT: Duration = Duration::from_secs(12);

pub(crate) fn wait_for_window(probe: impl FnMut() -> Result<Option<u64>>) -> Result<u64> {
    // The first window must compile Vulkan shaders on the emulated CPU.
    let seconds = if env::var_os("KADE_TEST_VM").is_some() {
        300
    } else {
        15
    };
    poll_until("native Wayland window", Duration::from_secs(seconds), probe)
}

pub(crate) fn wait<T>(
    description: &str,
    timeout: Duration,
    probe: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    // Software emulation also runs the compositor and Vulkan driver on the CPU.
    let timeout = if env::var_os("KADE_TEST_VM").is_some() {
        timeout * 8
    } else {
        timeout
    };
    poll_until(description, timeout, probe)
}

fn poll_until<T>(
    description: &str,
    timeout: Duration,
    mut probe: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    let deadline = Instant::now() + timeout;

    loop {
        if let Some(value) = probe()? {
            return Ok(value);
        }

        ensure!(
            Instant::now() < deadline,
            "Timed out waiting for {description}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn until(description: &str, probe: impl FnMut() -> Result<bool>) -> Result<()> {
    let mut probe = probe;
    wait(description, WAIT, || Ok(probe()?.then_some(())))
}

pub(crate) fn nonempty(path: &Path, description: &str) -> Result<String> {
    wait(description, WAIT, || match fs::read_to_string(path) {
        Ok(text) => Ok((!text.is_empty()).then_some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    })
}

pub(crate) fn shell_path(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\"'\"'"))
}

pub(crate) fn bin(name: &str) -> Result<PathBuf> {
    if let Some(dir) = env::var_os("KADE_TEST_BIN_DIR") {
        return Ok(PathBuf::from(dir).join(name));
    }

    let profile = Path::new(env!("CARGO_BIN_EXE_kade-desktop"))
        .parent()
        .context("Missing Cargo profile directory")?;
    Ok(profile.join(name))
}

pub(crate) fn set(env: &mut Env, name: &str, value: impl AsRef<OsStr>) {
    env.insert(name.into(), value.as_ref().to_owned());
}

pub(crate) fn command(env: &Env, program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);

    for name in [
        "WAYLAND_DISPLAY",
        "WAYLAND_SOCKET",
        "SWAYSOCK",
        "DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "AT_SPI_BUS_ADDRESS",
        "GPUI_HEADLESS",
        "KADE_SOCKET",
    ] {
        command.env_remove(name);
    }

    command.envs(env);
    command
}

pub(crate) fn output(command: &mut Command) -> Result<Vec<u8>> {
    let result = command
        .output()
        .with_context(|| format!("Run {command:?}"))?;
    ensure!(
        result.status.success(),
        "{}: {}",
        command.get_program().to_string_lossy(),
        String::from_utf8_lossy(&result.stderr)
    );

    Ok(result.stdout)
}

pub(crate) fn text(command: &mut Command) -> Result<String> {
    Ok(String::from_utf8(output(command)?)?)
}

pub(crate) fn feed(command: &mut Command, bytes: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write as _;

    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    child
        .stdin
        .take()
        .context("No standard input")?
        .write_all(bytes)?;

    let result = child.wait_with_output()?;
    ensure!(
        result.status.success(),
        "{}: {}",
        command.get_program().to_string_lossy(),
        String::from_utf8_lossy(&result.stderr)
    );

    Ok(result.stdout)
}

pub(crate) struct Process(pub Child);

impl Process {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self> {
        Ok(Self(
            command
                .spawn()
                .with_context(|| format!("Start {command:?}"))?,
        ))
    }

    pub(crate) fn signal(&self, signal: Signal) -> Result<()> {
        Ok(signal::kill(
            Pid::from_raw(self.0.id().try_into()?),
            signal,
        )?)
    }

    pub(crate) fn stop(&mut self) -> Result<()> {
        if self.0.try_wait()?.is_none() {
            self.signal(Signal::SIGTERM)?;

            if wait("process shutdown", Duration::from_secs(8), || {
                Ok(self.0.try_wait()?)
            })
            .is_err()
            {
                self.0.kill()?;
                self.0.wait()?;
            }
        }

        Ok(())
    }

    pub(crate) fn exited_cleanly(&mut self) -> Result<()> {
        let status = wait("window closes normally", Duration::from_secs(8), || {
            Ok(self.0.try_wait()?)
        })?;
        ensure!(status.success(), "Kade stopped with {status}");

        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("Cannot stop fixture process {}. {error:#}", self.0.id());
        }
    }
}

pub(crate) fn stop_output(producer: Pid, test: Result<()>) -> Result<()> {
    ensure!(producer.as_raw() > 1, "Invalid output producer PID");

    let stopped = signal::kill(producer, Signal::SIGTERM);
    test?;
    stopped.context("Stop the PTY output producer")
}

pub(crate) fn readable(reader: &impl AsFd, timeout: u16) -> Result<bool> {
    let mut descriptors = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
    Ok(poll::poll(&mut descriptors, timeout)? > 0)
}
