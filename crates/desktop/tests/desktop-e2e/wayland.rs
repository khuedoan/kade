use super::fixture::{self, Env, Process, WAIT};
use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

const BTN_LEFT: u32 = 272;
const BTN_RIGHT: u32 = 273;
const BTN_MIDDLE: u32 = 274;
const CONTROL: u32 = 4;
const SUPER: u32 = 64;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 900;

const KEYMAP: &[u8] = b"xkb_keymap {
    xkb_keycodes { include \"evdev+aliases(qwerty)\" };
    xkb_types { include \"complete\" };
    xkb_compatibility { include \"complete\" };
    xkb_symbols {
        include \"pc+us\"
        replace key <FK13> { [ dead_acute ] };
    };
};\0";

#[derive(Default)]
struct Seat {
    active: bool,
    serial: u32,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Seat {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Seat: ignore wl_seat::WlSeat);
delegate_noop!(Seat: ignore ZwpVirtualKeyboardManagerV1);
delegate_noop!(Seat: ignore ZwpVirtualKeyboardV1);
delegate_noop!(Seat: ignore ZwlrVirtualPointerManagerV1);
delegate_noop!(Seat: ignore ZwlrVirtualPointerV1);

struct Input {
    connection: Connection,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    started: Instant,
}

impl Input {
    fn connect(display: &Path, with_keymap: bool) -> Result<Self> {
        let connection = Connection::from_socket(UnixStream::connect(display)?)?;
        let (globals, queue) = registry_queue_init::<Seat>(&connection)?;
        let qh = queue.handle();

        let seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ())?;
        let keyboard = globals
            .bind::<ZwpVirtualKeyboardManagerV1, _, _>(&qh, 1..=1, ())?
            .create_virtual_keyboard(&seat, &qh, ());
        let pointer = globals
            .bind::<ZwlrVirtualPointerManagerV1, _, _>(&qh, 1..=1, ())?
            .create_virtual_pointer(Some(&seat), &qh, ());

        let input = Self {
            connection,
            pointer,
            keyboard,
            started: Instant::now(),
        };

        if with_keymap {
            input.set_keymap()?;
        } else {
            input.sync()?;
        }

        Ok(input)
    }

    fn set_keymap(&self) -> Result<()> {
        use std::io::Seek as _;
        use std::os::fd::AsFd as _;

        let mut keymap = tempfile::tempfile()?;
        keymap.write_all(KEYMAP)?;
        keymap.rewind()?;

        self.keyboard
            .keymap(1, keymap.as_fd(), KEYMAP.len().try_into()?);
        self.sync()
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "Wayland timestamps are milliseconds modulo 2^32"
    )]
    fn now(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    fn key(&self, code: u32, modifiers: u32) {
        if modifiers != 0 {
            self.keyboard.modifiers(modifiers, 0, 0, 0);
        }

        self.keyboard.key(self.now(), code, 1);
        self.keyboard.key(self.now(), code, 0);

        if modifiers != 0 {
            self.keyboard.modifiers(0, 0, 0, 0);
        }
    }

    fn sync(&self) -> Result<()> {
        self.connection.roundtrip()?;
        Ok(())
    }

    fn frame(&self) -> Result<()> {
        self.pointer.frame();
        self.sync()
    }
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Deserialize)]
pub(crate) struct Window {
    pub id: u64,
    pub name: Option<String>,
    pub pid: Option<u32>,
    app_id: Option<String>,
    shell: Option<String>,
    focused: bool,
    rect: Rect,
    nodes: Vec<Self>,
    floating_nodes: Vec<Self>,
}

fn collect_windows(node: Window, windows: &mut Vec<Window>) {
    if node.app_id.as_deref() == Some("dev.kade") && node.shell.as_deref() == Some("xdg_shell") {
        windows.push(node);
    } else {
        for child in node.nodes.into_iter().chain(node.floating_nodes) {
            collect_windows(child, windows);
        }
    }
}

pub(crate) struct Desktop {
    input: Input,
    pub env: Env,
    _compositor: Process,
}

impl Desktop {
    pub(crate) fn start(
        root: &Path,
        mut env: Env,
        render_node: Option<&OsStr>,
        with_keymap: bool,
    ) -> Result<Self> {
        let runtime = root.join("runtime");
        let config = root.join("sway.conf");
        fs::write(
            &config,
            format!(
                "xwayland disable\noutput * mode {WIDTH}x{HEIGHT}\n\
             default_border pixel 0\ndefault_floating_border pixel 0\n\
             floating_maximum_size -1 x -1\nfocus_on_window_activation focus\n\
             for_window [app_id=\"dev.kade\"] floating enable, border csd, move position center\n\
             bindsym Alt+F4 kill\n"
            ),
        )?;

        let log = root.join("sway.log");
        let log_file = File::create(&log)?;
        let mut sway = fixture::command(&env, "sway");
        sway.arg("--config")
            .arg(config)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_HEADLESS_OUTPUTS", "1")
            .stdout(log_file.try_clone()?)
            .stderr(log_file);

        if !with_keymap {
            sway.env("WLR_LIBINPUT_NO_DEVICES", "1");
        }

        match render_node {
            Some(node) => sway
                .env_remove("LIBGL_ALWAYS_SOFTWARE")
                .env("WLR_RENDER_DRM_DEVICE", node)
                .env("WLR_RENDERER", "gles2"),
            None => sway.env("WLR_RENDERER", "pixman"),
        };

        let mut compositor = Process::spawn(&mut sway)?;
        let display = fixture::wait("private Wayland socket", WAIT, || {
            use std::os::unix::fs::FileTypeExt as _;

            ensure!(
                compositor.0.try_wait()?.is_none(),
                "Sway stopped: {}",
                fs::read_to_string(&log)?
            );

            for entry in fs::read_dir(&runtime)? {
                let entry = entry?;
                if entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"wayland-")
                    && entry.file_type()?.is_socket()
                {
                    return Ok(Some(entry.path()));
                }
            }

            Ok(None)
        })?;

        let ipc = fixture::wait("Sway IPC socket", WAIT, || {
            for entry in fs::read_dir(&runtime)? {
                let entry = entry?;
                if entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"sway-ipc.")
                {
                    return Ok(Some(entry.path()));
                }
            }

            Ok(None)
        })?;

        fixture::set(
            &mut env,
            "WAYLAND_DISPLAY",
            display
                .file_name()
                .context("Missing Wayland display name")?,
        );
        fixture::set(&mut env, "SWAYSOCK", ipc);

        Ok(Self {
            input: Input::connect(&display, with_keymap)?,
            env,
            _compositor: compositor,
        })
    }

    pub(crate) fn set_keymap(&self) -> Result<()> {
        self.input.set_keymap()
    }

    pub(crate) fn cmd(&self, name: impl AsRef<OsStr>) -> Command {
        fixture::command(&self.env, name)
    }

    pub(crate) fn socket_path(&self) -> PathBuf {
        Path::new(&self.env[OsStr::new("XDG_RUNTIME_DIR")])
            .join(&self.env[OsStr::new("WAYLAND_DISPLAY")])
    }

    pub(crate) fn set_refresh_rate(&self, hz: u32) -> Result<()> {
        let reply: serde_json::Value = serde_json::from_slice(&fixture::output(
            self.cmd("swaymsg")
                .args(["--raw", "--", "output", "HEADLESS-1", "mode", "--custom"])
                .arg(format!("{WIDTH}x{HEIGHT}@{hz}Hz")),
        )?)?;
        ensure!(reply[0]["success"] == true, "Set output mode: {reply}");

        let outputs: serde_json::Value =
            serde_json::from_slice(&fixture::output(self.cmd("swaymsg").args([
                "--raw",
                "-t",
                "get_outputs",
            ]))?)?;
        ensure!(
            outputs[0]["current_mode"]["refresh"] == hz * 1000,
            "Sway did not select {hz} Hz: {outputs}"
        );

        Ok(())
    }

    pub(crate) fn windows(&self) -> Result<Vec<Window>> {
        let root = serde_json::from_slice(&fixture::output(
            self.cmd("swaymsg").args(["--raw", "-t", "get_tree"]),
        )?)?;

        let mut windows = Vec::new();
        collect_windows(root, &mut windows);
        Ok(windows)
    }

    pub(crate) fn focused(&self) -> Result<Option<u64>> {
        Ok(self
            .windows()?
            .into_iter()
            .find(|window| window.focused)
            .map(|window| window.id))
    }

    fn window_command(&self, id: u64, action: &str) -> Result<()> {
        let replies: Vec<serde_json::Value> = serde_json::from_slice(&fixture::output(
            self.cmd("swaymsg")
                .arg("--raw")
                .arg(format!("[con_id={id}] {action}")),
        )?)?;
        ensure!(
            !replies.is_empty() && replies.iter().all(|reply| reply["success"] == true),
            "Sway command {action:?} failed: {replies:?}"
        );

        Ok(())
    }

    pub(crate) fn focus(&self, id: u64) -> Result<()> {
        self.window_command(id, "focus")?;
        fixture::wait("Wayland window focus", WAIT, || {
            Ok((self.focused()? == Some(id)).then_some(()))
        })
    }

    pub(crate) fn geometry(&self, id: u64) -> Result<Rect> {
        self.windows()?
            .into_iter()
            .find(|window| window.id == id)
            .map(|window| window.rect)
            .context("Wayland window no longer exists")
    }

    pub(crate) fn resize(&self, id: u64, width: u32, height: u32) -> Result<()> {
        self.window_command(
            id,
            &format!("resize set width {width} px height {height} px, move position center"),
        )?;

        fixture::wait("Wayland window resize", WAIT, || {
            let rect = self.geometry(id)?;
            Ok((rect.width == width && rect.height == height).then_some(()))
        })
    }
}
