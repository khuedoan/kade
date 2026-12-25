//! Shared fixtures for desktop tests. Each Rig owns its home and compositor.

mod accessibility;
mod actions;
mod activity_sidebar;
mod catalog;
mod client_control;
mod connection;
mod cross_host;
mod distributed;
mod forwarding;
mod graphics;
mod history;
mod image_paste;
pub(super) mod input;
mod interaction;
mod liveprefs;
mod navigation;
mod pairing;
mod pane_drop;
mod panels;
mod panes;
mod picker;
mod preferences;
mod previews;
mod restore;
mod services;
mod sessions;
mod shared_hosts;
mod shortcuts;
mod soak;
mod tab_selection;
mod theme_palette;
mod upload;
mod window;
mod workflow;

use crate::fixture::{self, Env, Process};
use crate::mesh::Route;
use crate::wayland::Desktop;
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use kade_protocol::terminal::{self, GridSize};
use nix::sys::signal::{self, Signal};
use nix::sys::socket;
use nix::sys::socket::sockopt::PeerCredentials;
use nix::unistd::Pid;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::time::Duration;
use std::{env, iter, thread};

const SELECTION: [u8; 3] = [0x45, 0x41, 0x3e];
pub(crate) use workflow::run_mesh;

const ACCENT: [u8; 3] = rgb(DARK.accent);
const FLOAT_EDGE: [u8; 3] = [0x30, 0x30, 0x30];

pub(crate) struct Rig {
    pub display: Desktop,
    root: tempfile::TempDir,
    screenshots: Option<PathBuf>,
    host: Option<Process>,
}

#[derive(Debug, PartialEq, Eq)]
struct ShellGeometry {
    pid: Pid,
    size: GridSize,
}

#[derive(Debug, PartialEq, Eq)]
struct PaneShell {
    block: kade_protocol::BlockId,
    terminal: String,
    pid: Pid,
}

const fn rgb(color: u32) -> [u8; 3] {
    let [_, r, g, b] = color.to_be_bytes();
    [r, g, b]
}

fn parse_pid(text: &str) -> Result<Pid> {
    let pid: i32 = text
        .trim()
        .parse()
        .with_context(|| format!("Missing or invalid shell PID {text:?}"))?;
    ensure!(pid > 0, "Invalid shell PID {pid}");
    Ok(Pid::from_raw(pid))
}

impl FromStr for ShellGeometry {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let mut parts = text.split_whitespace();
        let pid = parse_pid(parts.next().context("Missing shell PID")?)?;
        let rows = parts.next().context("Missing PTY rows")?.parse()?;
        let columns = parts.next().context("Missing PTY columns")?.parse()?;
        ensure!(
            parts.next().is_none() && rows > 0 && columns > 0,
            "Invalid PTY size {text:?}"
        );

        Ok(Self {
            pid,
            size: GridSize { rows, columns },
        })
    }
}

impl Rig {
    fn write_config(&self, lua: &str) -> Result<()> {
        let dir = self.path("config/kade");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("next.lua"), lua)?;
        fs::rename(dir.join("next.lua"), dir.join("config.lua"))?;
        Ok(())
    }

    fn record_opens(&mut self) -> Result<PathBuf> {
        let opener = self.path("xdg-open");
        fs::write(
            &opener,
            "#!/bin/sh\nprintf '%s' \"$1\" > \"$HOME/opened\"\n",
        )?;
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o700))?;

        let path = env::join_paths(
            iter::once(self.path(""))
                .chain(env::split_paths(&self.display.env[OsStr::new("PATH")])),
        )?;
        fixture::set(&mut self.display.env, "PATH", path);

        Ok(self.path("opened"))
    }

    pub(crate) fn peer_id(&self) -> Result<String> {
        fixture::text(self.display.cmd(fixture::bin("kade")?).args(["peer", "id"]))
    }

    fn publisher(&self, workspace: &Path) -> Result<Command> {
        let mut command = self.display.cmd(fixture::bin("kade")?);
        command.arg("peer");
        command.env("KADE_IDENTITY_FILE", workspace.join("test-publisher.key"));
        Ok(command)
    }

    fn publish(&self, args: &[&str]) -> Result<(Process, String)> {
        self.publish_at(&self.session_dir(), args)
    }

    fn publish_at(&self, workspace: &Path, args: &[&str]) -> Result<(Process, String)> {
        let client = self.peer_id()?;
        let ticket = workspace.join("host-ticket");
        let publisher = Process::spawn(
            self.publisher(workspace)?
                .args([
                    "serve",
                    "--direct-only",
                    "--allow",
                    client.trim(),
                    "--session-dir",
                ])
                .arg(workspace)
                .args(args)
                .stdout(File::create(&ticket)?),
        )?;

        let ticket = fixture::nonempty(&ticket, "Iroh host ticket")?;
        Ok((publisher, ticket))
    }

    fn try_new() -> Result<Self> {
        Self::with_render_node(None)
    }

    pub(super) fn with_host() -> Result<Self> {
        let mut rig = Self::try_new()?;
        rig.start_host(None)?;
        Ok(rig)
    }

    pub(super) fn open_host(&self) -> Result<(Process, u64)> {
        self.open(&[
            "--host-dir",
            self.session_dir().to_str().context("Invalid host path")?,
        ])
    }

    pub(crate) fn with_test_renderer() -> Result<Self> {
        let render_node = env::var_os("KADE_FRAME_RENDER_NODE");
        let icd = env::var_os("KADE_FRAME_VULKAN_ICD");
        ensure!(
            render_node.is_some() == icd.is_some(),
            "Set both KADE_FRAME_RENDER_NODE and KADE_FRAME_VULKAN_ICD for a GPU run"
        );

        let mut rig = Self::with_render_node(render_node.as_deref())?;
        if let (Some(node), Some(icd)) = (render_node, icd) {
            println!(
                "GLES2 compositor on {} · Vulkan app with {}",
                Path::new(&node).display(),
                Path::new(&icd).display()
            );
            rig.display.env.insert("VK_DRIVER_FILES".into(), icd);
            rig.display.env.remove(OsStr::new("LIBGL_ALWAYS_SOFTWARE"));
        } else {
            println!("Pixman compositor · software Vulkan app");
        }

        Ok(rig)
    }

    pub(crate) fn with_render_node(render_node: Option<&OsStr>) -> Result<Self> {
        Self::start(render_node, true)
    }

    fn start(render_node: Option<&OsStr>, with_keymap: bool) -> Result<Self> {
        let root = tempfile::Builder::new()
            .prefix("kade-e2e-")
            .tempdir_in("/tmp")?;
        let mut env = Env::new();
        let runtime = root.path().join("runtime");
        fs::create_dir(&runtime)?;
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))?;

        let compose = root.path().join("Compose");
        fs::write(&compose, "<dead_acute> <e> : \"é\" U00E9\n")?;

        for (key, value) in [
            ("HOME", root.path().to_owned()),
            ("XDG_RUNTIME_DIR", runtime),
            ("XDG_CACHE_HOME", root.path().join("cache")),
            ("XDG_CONFIG_HOME", root.path().join("config")),
            ("XDG_DATA_HOME", root.path().join("data")),
            ("XDG_STATE_HOME", root.path().join("state")),
            ("KADE_IDENTITY_FILE", root.path().join("client.key")),
            ("XCOMPOSEFILE", compose),
        ] {
            fixture::set(&mut env, key, value);
        }

        for (key, value) in [
            ("SHELL", "/bin/sh"),
            ("KADE_HOST_NAME", "This computer"),
            ("GSETTINGS_BACKEND", "memory"),
            ("LIBGL_ALWAYS_SOFTWARE", "1"),
            ("XDG_SESSION_TYPE", "wayland"),
        ] {
            fixture::set(&mut env, key, value);
        }

        let path = env::join_paths(
            iter::once(fixture::bin("")?)
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )?;
        fixture::set(&mut env, "PATH", path);

        let display = Desktop::start(root.path(), env, render_node, with_keymap)?;
        let screenshots = env::var_os("KADE_SCREENSHOTS").map(PathBuf::from);
        if let Some(directory) = &screenshots {
            fs::create_dir_all(directory)?;
        }

        Ok(Self {
            display,
            root,
            screenshots,
            host: None,
        })
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// The test host has its own address. The desktop starts the server of this computer.
    pub(crate) fn session_dir(&self) -> PathBuf {
        self.path("runtime/host")
    }

    fn local_endpoint(&self) -> PathBuf {
        self.path("runtime/kade/tty.sock")
    }

    fn endpoint(&self) -> PathBuf {
        self.session_dir().join("tty.sock")
    }

    fn start_host(&mut self, route: Option<&Route>) -> Result<()> {
        self.start_named_host(route, "Build machine")
    }

    fn start_named_host(&mut self, route: Option<&Route>, name: &str) -> Result<()> {
        let host = fixture::bin("kade")?;
        let mut launch = route.map_or_else(
            || self.display.cmd(&host),
            |route| route.host.command(&self.display.env, &host),
        );

        self.host = Some(Process::spawn(
            launch
                .env("KADE_HOST_NAME", name)
                .arg("host")
                .env("KADE_SOCKET", self.endpoint()),
        )?);
        fixture::until("headless host", || Ok(is_socket(&self.endpoint())))
    }

    pub(crate) fn open(&self, args: &[&str]) -> Result<(Process, u64)> {
        self.open_binary(&fixture::bin("kade-desktop")?, args)
    }

    fn open_binary(&self, executable: &Path, args: &[&str]) -> Result<(Process, u64)> {
        self.open_command(self.display.cmd(executable).args(args))
    }

    fn open_command(&self, command: &mut Command) -> Result<(Process, u64)> {
        let mut app = Process::spawn(command)?;
        let window = fixture::wait_for_window(|| {
            ensure!(
                app.0.try_wait()?.is_none(),
                "Kade exited while opening a window"
            );

            Ok(self
                .display
                .windows()?
                .into_iter()
                .find(|window| window.pid == Some(app.0.id()))
                .map(|window| window.id))
        })?;

        self.display.focus(window)?;
        thread::sleep(Duration::from_millis(400));

        Ok((app, window))
    }

    pub(super) fn wait_for_host(&self, window: u64, host: &str) -> Result<()> {
        let title = format!("Kade · {host}");
        fixture::until(&format!("the window reports {host}"), || {
            Ok(self
                .display
                .windows()?
                .iter()
                .any(|w| w.id == window && w.name.as_deref() == Some(title.as_str())))
        })
    }

    pub(crate) fn cmd(&self, line: &str) -> Result<()> {
        self.display.type_text(line, 4)?;
        self.display.keys(&["Return"])
    }

    fn record_line(&self, name: &str) -> Result<PathBuf> {
        let path = self.path(name);
        self.cmd(&format!(
            r#"IFS= read -r line && printf '%s\n' "$line" > {}"#,
            fixture::shell_path(&path)
        ))?;
        Ok(path)
    }

    #[track_caller]
    fn expect_line(&self, expected: &str, input: impl FnOnce() -> Result<()>) -> Result<()> {
        let path = self.record_line("received-line")?;
        input()?;

        let line = fixture::nonempty(&path, "a complete input line at the shell")?;
        fs::remove_file(path)?;
        assert_eq!(line, format!("{expected}\n"));
        Ok(())
    }

    fn palette(&self, action: &str) -> Result<()> {
        self.display.keys(&["alt+p"])?;
        self.cmd(action)
    }

    fn pick_session(&self, window: u64, query: &str) -> Result<()> {
        self.pick_result(window, "alt+m", query)
    }

    fn pick_result(&self, window: u64, shortcut: &str, query: &str) -> Result<()> {
        self.display.keys(&[shortcut])?;
        self.filter_picker(window, query)?;
        self.display.keys(&["Return"])
    }

    fn filter_picker(&self, window: u64, query: &str) -> Result<()> {
        self.display.type_text(query, 4)?;
        fixture::until(&format!("the picker selects {query:?}"), || {
            self.picker_has_selection(window, 70)
        })
    }

    fn record_input(&self) -> Result<PathBuf> {
        let input = self.path("input");
        self.cmd(&format!(
            "stty -icanon -echo; tee {} | sh",
            fixture::shell_path(&input)
        ))?;
        fixture::until("the shell is ready for input", || Ok(input.exists()))?;
        Ok(input)
    }

    pub(crate) fn shell(&self, name: &str, expression: &str, description: &str) -> Result<String> {
        let path = self.path(name);
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(error)
                .with_context(|| format!("Cannot clear previous output at {}", path.display()));
        }

        self.cmd(&format!(
            "echo {expression} > {}",
            fixture::shell_path(&path)
        ))?;
        fixture::nonempty(&path, description)
    }

    pub(crate) fn shell_pid(&self, description: &str) -> Result<Pid> {
        parse_pid(&self.shell("shell-pid", "$$", description)?)
    }

    fn pane_shell(&self, description: &str) -> Result<PaneShell> {
        let identity = self.shell(
            "pane-shell",
            r#""$KADE_TERMINAL" "$KADE_BLOCK" $$"#,
            description,
        )?;
        let (terminal, rest) = identity.split_once(' ').context("Missing block ID")?;
        let (block, pid) = rest.split_once(' ').context("Missing shell PID")?;
        ensure!(
            terminal::valid_name(terminal),
            "Invalid terminal ID {terminal:?}"
        );

        Ok(PaneShell {
            block: block.parse().map_err(anyhow::Error::msg)?,
            terminal: terminal.to_owned(),
            pid: parse_pid(pid)?,
        })
    }

    #[track_caller]
    pub(crate) fn expect_shell(&self, pid: Pid, description: &str) -> Result<()> {
        assert_eq!(self.shell_pid(description)?, pid, "{description}");
        Ok(())
    }

    fn shell_geometry(&self, name: &str) -> Result<ShellGeometry> {
        let text = self.shell(&format!("geometry-{name}"), "$$ $(stty size)", name)?;
        text.parse()
            .with_context(|| format!("Cannot read shell geometry for {name}"))
    }

    fn fitted_shell(&self, name: &str) -> Result<ShellGeometry> {
        self.resized_shell(name, Some(GridSize::INITIAL))
    }

    fn resized_shell(&self, name: &str, previous: Option<GridSize>) -> Result<ShellGeometry> {
        fixture::wait(name, fixture::WAIT, || {
            let shell = self.shell_geometry(name)?;
            Ok((Some(shell.size) != previous).then_some(shell))
        })
    }

    /// Every terminal on this computer. Empty before the desktop starts its server.
    fn local_panes(&self) -> Result<BTreeSet<String>> {
        if !is_socket(&self.local_endpoint()) {
            return Ok(BTreeSet::new());
        }
        Ok(catalog::terminal_rows(&fixture::text(
            self.display.cmd(fixture::bin("kade")?).arg("terminals"),
        )?)?
        .into_iter()
        .map(|row| row.name)
        .collect())
    }

    fn server_pid(&self) -> Result<Pid> {
        let stream = UnixStream::connect(self.local_endpoint())?;
        Ok(Pid::from_raw(
            socket::getsockopt(&stream, PeerCredentials)?.pid(),
        ))
    }

    fn stop_server(&self) -> Result<()> {
        let Ok(server) = self.server_pid() else {
            return Ok(());
        };
        signal::kill(server, Signal::SIGTERM)?;
        fixture::until("the server stops", || {
            Ok(!is_socket(&self.local_endpoint()))
        })
    }

    fn screenshot(&self, window: Option<u64>, name: &str) -> Result<()> {
        if let Some(directory) = &self.screenshots {
            let rect = window.map(|id| self.display.geometry(id)).transpose()?;
            self.display.capture(rect, &directory.join(name))?;
        }

        Ok(())
    }

    fn picker_has_selection(&self, window: u64, top: u32) -> Result<bool> {
        let mut rect = self.display.geometry(window)?;
        if top >= rect.height {
            return Ok(false);
        }

        rect.x += rect.width.saturating_sub(100) / 2;
        rect.y += top;
        rect.width = rect.width.min(100);
        rect.height = (rect.height - top).min(120);

        let frame = self.display.pixels(rect)?;
        Ok(frame.pixels().any(|pixel| pixel.0 == [0x39, 0x39, 0x39]))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Err(error) = self.stop_server() {
            eprintln!("Cannot stop the test server. {error:#}");
        }

        drop(self.host.take());
    }
}

struct Release([PathBuf; 2]);

impl Drop for Release {
    fn drop(&mut self) {
        for path in &self.0 {
            if let Err(error) = fs::write(path, []) {
                eprintln!(
                    "Cannot release the test shell at {}. {error}",
                    path.display()
                );
            }
        }
    }
}

fn while_paused<T>(process: &Process, action: impl FnOnce() -> Result<T>) -> Result<T> {
    while_pid_paused(Pid::from_raw(process.0.id().try_into()?), action)
}

fn while_pid_paused<T>(pid: Pid, action: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Resume(Pid);

    impl Drop for Resume {
        fn drop(&mut self) {
            if let Err(error) = signal::kill(self.0, Signal::SIGCONT) {
                eprintln!("Cannot resume test process {}. {error}", self.0);
            }
        }
    }

    signal::kill(pid, Signal::SIGSTOP)?;
    let _resume = Resume(pid);
    action()
}

fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt as _;

    path.metadata()
        .is_ok_and(|meta| meta.file_type().is_socket())
}

fn collect_files(directory: &Path, extension: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            files.extend(collect_files(&entry.path(), extension)?);
        } else if entry.path().extension() == Some(OsStr::new(extension)) {
            files.push(entry.path());
        }
    }

    Ok(files)
}
