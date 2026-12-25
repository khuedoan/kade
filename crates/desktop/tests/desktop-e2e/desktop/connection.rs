use super::Rig;
use super::catalog::View;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_client::api;
use kade_client::terminal::viewer::KEY_EVENT_CAPACITY;
use kade_protocol::api::framing::{COMMAND, PROBE};
use kade_protocol::api::request::ApiRequest;
use kade_protocol::api::window::WindowView;
use kade_protocol::frame;
use kade_protocol::terminal::{
    FIT, FOCUS_REPORT, INTENT, Intent, KeyAction, MouseAction, MouseButton, VIEW_PROGRESS,
    ViewInput,
};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;
use std::{fs, io, slice, thread};

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_never_runs_a_command_suffix_after_the_first_catalog() -> Result<()> {
    let rig = Rig::with_host()?;
    rig.cli(&[
        "send",
        "--submit",
        "main",
        r"printf '\033[48;2;12;207;123m                    \033[0m\n'",
    ])?;
    let host = rig.host.as_ref().context("Missing host")?;
    let (_app, window) = super::while_paused(host, || {
        let opened = rig.open_host()?;
        rig.display.type_text("echo unverified ", 5)?;
        Ok(opened)
    })?;
    fixture::until("the first terminal screen", || {
        rig.has_color(window, [12, 207, 123], 500)
    })?;
    let discarded = rig.path("unverified");
    rig.cmd(&format!(
        "echo suffix > {}",
        fixture::shell_path(&discarded)
    ))?;
    rig.screenshot(Some(window), "startup-input-discarded.png")?;
    ensure!(!discarded.exists(), "The terminal ran unverified input");
    rig.display.keys(&["Escape"])?;
    let entered = rig.path("confirmed");
    rig.cmd(&format!("echo safe >> {}", fixture::shell_path(&entered)))?;
    let result = fixture::nonempty(&entered, "first complete command after Esc")?;
    assert_eq!(result.trim(), "safe");
    ensure!(!discarded.exists(), "The terminal ran unverified input");
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_interrupted_restore() -> Result<()> {
    interrupted_restore(Interruption::Snapshot)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_incomplete_command_after_reconnect() -> Result<()> {
    interrupted_restore(Interruption::Reconnect)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_command_during_failed_write() -> Result<()> {
    interrupted_restore(Interruption::Write)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_server_update() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (mut app, _) = rig.open(&["--local"])?;
    let original = rig.attached_shell()?;
    let previous = View::read(&rig.saved_layout()?)?
        .process("main")
        .context("saved shell")?;
    let server = rig.server_pid()?;
    rig.display.keys(&["alt+F4"])?;
    app.exited_cleanly()?;

    for restart in [false, true] {
        let proxy = Proxy::replace(rig.local_endpoint().with_file_name("app.sock"))?;
        let check = thread::spawn(move || proxy.change_build());
        let (mut app, _) = rig.open(&["--local"])?;
        check.join().expect("update proxy")?;
        rig.accessible(&["Later"])?;
        rig.accessible(&["Restart"])?;
        let expected = if restart {
            rig.display.keys(&["Down", "Return"])?;
            fixture::until("the new local server starts", || {
                Ok(rig.server_pid().is_ok_and(|pid| pid != server))
            })?;
            let shell = rig.attached_shell()?;
            ensure!(shell != original);
            fixture::until("the desktop saves the new host identity", || {
                rig.saved_view(|view| {
                    view.process("main")
                        .is_some_and(|now| now.boot != previous.boot)
                })
            })?;
            shell
        } else {
            rig.display.keys(&["Return"])?;
            ensure!(rig.server_pid()? == server);
            original
        };
        rig.cli(&[
            "send",
            "--submit",
            "main",
            r#"printf '\033]2;shell %s\007' "$$""#,
        ])?;
        rig.accessible(&[&format!("shell {expected}"), "selected"])?;
        rig.expect_shell(expected, "type into the displayed shell")?;
        rig.display.keys(&["alt+F4"])?;
        app.exited_cleanly()?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Interruption {
    Snapshot,
    Reconnect,
    Write,
}

pub(super) struct Proxy {
    socket: PathBuf,
    original: PathBuf,
    listener: UnixListener,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Err(error) = fs::rename(&self.original, &self.socket) {
            eprintln!(
                "Cannot restore test socket {}: {error}",
                self.socket.display()
            );
        }
    }
}

impl Proxy {
    fn try_new(rig: &Rig) -> Result<Self> {
        Self::replace(rig.local_endpoint())
    }

    pub(super) fn replace(socket: PathBuf) -> Result<Self> {
        let original = socket.with_extension("original");
        fs::rename(&socket, &original)?;

        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(error) => {
                fs::rename(&original, &socket)
                    .with_context(|| format!("Restore socket after bind failed. {error}"))?;
                return Err(error.into());
            }
        };

        Ok(Self {
            socket,
            original,
            listener,
        })
    }

    pub(super) fn next_connection(&self) -> Result<UnixStream> {
        ensure!(
            fixture::readable(&self.listener, 12000)?,
            "Missing PTY connection"
        );

        let (desktop, _) = self.listener.accept()?;
        desktop.set_read_timeout(Some(WAIT))?;
        Ok(desktop)
    }

    pub(super) fn forward_viewer(&self) -> Result<()> {
        use kade_protocol::terminal::{Address, AttachMode, AttachRequest, BOUND};

        let mut desktop = self.next_connection()?;
        let (op, payload) = frame::read_frame(&mut desktop)?;
        ensure!(op == BOUND, "A second window opened a second subscription");
        ensure!(matches!(
            AttachRequest::decode(&payload)?,
            AttachRequest::Open {
                address: Address::Bound(_),
                mode: AttachMode::Watch,
                ..
            }
        ));
        let mut host = UnixStream::connect(&self.original)?;
        frame::write_frame(&mut host, op, &payload)?;
        relay(desktop, host)
    }

    pub(super) fn expect_idle(self) -> Result<()> {
        ensure!(
            !fixture::readable(&self.listener, 0)?,
            "Unexpected extra subscription"
        );
        Ok(())
    }

    fn change_build(self) -> Result<()> {
        let mut desktop = self.next_connection()?;
        let mut check: serde_json::Value = serde_json::from_reader(&desktop)?;
        check["Check"]["build"]["version"] = "different".into();
        let mut server = UnixStream::connect(&self.original)?;
        server.set_read_timeout(Some(WAIT))?;
        serde_json::to_writer(&server, &check)?;
        server.shutdown(Shutdown::Write)?;
        io::copy(&mut server, &mut desktop)?;
        Ok(())
    }

    pub(super) fn workspace_request(self) -> Result<(UnixStream, ApiRequest)> {
        let mut client = self.next_connection()?;
        ensure!(frame::read_frame(&mut client)?.0 == PROBE);

        let server = UnixStream::connect(&self.original)?;
        let info = api::probe(&mut &server, &mut &server)?;
        frame::write_frame(&mut client, PROBE, &serde_json::to_vec(&info)?)?;

        let (op, data) = frame::read_frame(&mut client)?;
        ensure!(op == COMMAND);
        Ok((client, serde_json::from_slice(&data)?))
    }

    fn terminal(&self) -> Result<(UnixStream, Vec<u8>)> {
        use kade_protocol::terminal::{AttachMode, AttachRequest, BOUND};

        loop {
            let mut desktop = self.next_connection()?;
            let (op, name) = frame::read_frame(&mut desktop)?;
            if op == BOUND
                && matches!(
                    AttachRequest::decode(&name)?,
                    AttachRequest::Open {
                        mode: AttachMode::Active | AttachMode::Watch,
                        ..
                    }
                )
            {
                return Ok((desktop, name));
            }
            let mut host = UnixStream::connect(&self.original)?;
            frame::write_frame(&mut host, op, &name)?;
            relay(desktop, host)?;
        }
    }

    fn accept(&self) -> Result<(UnixStream, UnixStream)> {
        use kade_protocol::terminal::{BOUND, CURSOR};

        let (mut desktop, name) = self.terminal()?;
        let mut host = UnixStream::connect(&self.original)?;
        host.set_read_timeout(Some(WAIT))?;
        frame::write_frame(&mut host, BOUND, &name)?;

        let (kind, address) = frame::read_frame(&mut host)?;
        ensure!(kind == BOUND);
        frame::write_frame(&mut desktop, kind, &address)?;
        let (op, cursor) = frame::read_frame(&mut host)?;
        ensure!(op == CURSOR);
        frame::write_frame(&mut desktop, op, &cursor)?;

        Ok((host, desktop))
    }
}

fn relay(desktop: UnixStream, host: UnixStream) -> Result<()> {
    desktop.set_read_timeout(None)?;
    for (mut from, mut to) in [(desktop.try_clone()?, host.try_clone()?), (host, desktop)] {
        thread::spawn(move || {
            drop(io::copy(&mut from, &mut to));
            drop(to.shutdown(Shutdown::Write));
        });
    }
    Ok(())
}

fn forward_until(host: &mut UnixStream, desktop: &mut UnixStream, marker: u8) -> Result<()> {
    loop {
        let (op, bytes) = frame::read_frame(host)?;
        frame::write_frame(desktop, op, &bytes)?;

        if op == marker {
            return Ok(());
        }
    }
}

fn next_view_message(desktop: &mut UnixStream) -> Result<(u8, Vec<u8>)> {
    loop {
        let (op, data) = frame::read_frame(desktop)?;
        if !matches!(op, b'f' | FIT | FOCUS_REPORT) {
            return Ok((op, data));
        }
    }
}

fn next_input(desktop: &mut UnixStream) -> Result<Intent> {
    loop {
        let (op, data) = next_view_message(desktop)?;
        match op {
            INTENT => {
                let message = frame::read_message(desktop, data)?;
                let view = serde_json::from_slice::<ViewInput>(&message)?;
                match view.intent {
                    Intent::Mouse {
                        action: MouseAction::Motion(None),
                        ..
                    } => (),
                    Intent::Key(key) if key.action == KeyAction::Release => (),
                    intent => return Ok(intent),
                }
            }
            _ => anyhow::bail!("Unexpected client frame {op}"),
        }
    }
}

fn interrupted_restore(point: Interruption) -> Result<()> {
    use kade_protocol::terminal::{AttachMode, AttachRequest};
    use std::io::Write as _;

    let rig = Rig::try_new()?;
    let (mut app, window) = rig.open(&[])?;
    let pid = rig.shell_pid("a running shell")?;

    rig.cmd(r"printf '\033[48;2;12;207;123m                    \033[0m\n'")?;
    let marker = |window| rig.has_color(window, [12, 207, 123], 1000);
    fixture::until("the terminal displays the color marker", || marker(window))?;
    app.stop()?;

    let proxy = Proxy::try_new(&rig)?;
    let (_app, window) = rig.open(&[])?;
    let (mut host, mut desktop) = proxy.accept()?;
    let (op, record) = frame::read_frame(&mut host)?;
    ensure!(op == b'k' && !record.is_empty());

    let mut frame = Vec::new();
    frame::write_frame(&mut frame, op, &record)?;
    desktop.write_all(&frame[..frame.len() - 1])?;
    if matches!(point, Interruption::Write) {
        desktop.write_all(&frame[frame.len() - 1..])?;
        forward_until(&mut host, &mut desktop, b'r')?;
        frame::write_frame(
            &mut desktop,
            b'o',
            b"\x1b[2J\x1b[H\x1b[48;2;212;67;122m                    \x1b[0m",
        )?;
        fixture::until("first screen is applied", || {
            rig.has_color(window, [212, 67, 122], 1000)
        })?;
        desktop.shutdown(Shutdown::Read)?;
        rig.display.type_text("false && ", 12)?;
    } else {
        desktop.shutdown(Shutdown::Both)?;
    }

    drop(host);
    let (pending, request) = proxy.terminal()?;
    drop(desktop);
    ensure!(matches!(
        AttachRequest::decode(&request)?,
        AttachRequest::Open {
            mode: AttachMode::Watch,
            ..
        }
    ));
    if matches!(point, Interruption::Reconnect) {
        rig.display.type_text("false && ", 10)?;
    }

    drop(proxy);
    drop(pending);
    fixture::until(
        "the original screen returns after a broken snapshot",
        || marker(window),
    )?;

    let partial = rig.path("partial");
    if !matches!(point, Interruption::Snapshot) {
        rig.cmd(&format!("echo partial > {}", fixture::shell_path(&partial)))?;
        rig.display.keys(&["Escape", "ctrl+c"])?;
    }

    let restored = rig.shell_pid("input after recovery");
    ensure!(
        !partial.exists(),
        "The shell ran the rest of a command after its prefix was lost"
    );
    ensure!(restored? == pid);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn late_keyboard() -> Result<()> {
    let rig = Rig::start(None, false)?;
    let (mut app, window) = rig.open(&[])?;

    rig.display.set_keymap()?;
    rig.display.keys(&["alt+p", "Escape"])?;
    thread::sleep(Duration::from_millis(250));
    ensure!(
        app.0.try_wait()?.is_none(),
        "Kade stopped when the keyboard map arrived"
    );

    rig.display.focus(window)?;
    rig.shell_pid("terminal accepts late keyboard input")?;
    ensure!(rig.display.focused()? == Some(window));

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_control() -> Result<()> {
    let rig = Rig::try_new()?;
    let display = &rig.display;
    let (mut first, first_window) = rig.open(&[])?;
    let pid = rig.shell_pid("local shell is ready")?;
    rig.palette("Take pane control")?;

    let (_second, second_window) = rig.open(&[])?;
    rig.palette("Request pane control")?;
    let pending = rig.path("waiting-input");
    rig.cmd(&format!("touch {}", fixture::shell_path(&pending)))?;

    display.focus(first_window)?;
    rig.expect_shell(pid, "original viewer still controls the shell")?;
    ensure!(!pending.exists(), "waiting viewer sent input");

    first.stop()?;
    display.focus(second_window)?;
    rig.expect_shell(pid, "waiting viewer controls the same shell")?;

    Ok(())
}
