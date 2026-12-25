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

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_drag_ends_with_the_connection() -> Result<()> {
    let rig = Rig::try_new()?;
    let (mut app, window) = rig.open(&[])?;
    let pid = rig.shell_pid("local shell")?;
    rig.cmd(r"printf '\033[48;2;12;207;123m                    \033[0m\n'")?;
    let original = |window| rig.has_color(window, [12, 207, 123], 1000);
    fixture::until("original screen", || original(window))?;
    app.stop()?;

    let proxy = Proxy::try_new(&rig)?;
    let (_app, window) = rig.open(&[])?;
    let screen = |red| -> Result<UnixStream> {
        let (mut host, mut desktop) = proxy.accept()?;
        forward_until(&mut host, &mut desktop, b'r')?;
        let (op, count) = next_view_message(&mut desktop)?;
        ensure!(
            op == VIEW_PROGRESS && count == 0_u64.to_be_bytes(),
            "expected a fresh screen"
        );

        let marker =
            format!("\x1b[?1002h\x1b[?1006h\x1b[2J\x1b[H\x1b[48;2;{red};67;122m        \x1b[0m");
        frame::write_frame(&mut desktop, b'o', marker.as_bytes())?;
        fixture::until("mouse tracking active", || {
            rig.has_color(window, [red, 67, 122], 500)
        })?;

        Ok(desktop)
    };

    let mut first = screen(212)?;
    rig.display.move_pointer(window, 510, 310)?;
    rig.display.press()?;
    let Intent::Mouse {
        action: MouseAction::Press(MouseButton::Left),
        position,
        ..
    } = next_input(&mut first)?
    else {
        anyhow::bail!("Expected a left button press");
    };

    first.shutdown(Shutdown::Both)?;
    let mut next = screen(61)?;

    rig.display.release()?;
    rig.display.send_key("a")?;
    ensure!(
        matches!(next_input(&mut next)?, Intent::Key(key) if key.key == "a"),
        "old release reached the new screen"
    );

    rig.display.click()?;
    for press in [true, false] {
        let Intent::Mouse {
            action,
            position: point,
            ..
        } = next_input(&mut next)?
        else {
            anyhow::bail!("Expected a mouse event");
        };
        ensure!(matches!(
            (press, action),
            (true, MouseAction::Press(MouseButton::Left))
                | (false, MouseAction::Release(MouseButton::Left))
        ));
        ensure!(position == point, "click moved after reconnect");
    }

    drop(proxy);
    next.shutdown(Shutdown::Both)?;
    fixture::until("the real screen returns", || original(window))?;
    assert_eq!(rig.shell_pid("input after the drag")?, pid);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_copy_while_loading_history() -> Result<()> {
    loading_history(HistoryAction::Copy)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_search_while_loading_history() -> Result<()> {
    loading_history(HistoryAction::Search)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_cancel_copy_while_loading_history() -> Result<()> {
    loading_history(HistoryAction::Leave)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_hosted_focus_cancels_copy_while_loading_history() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    rig.shell_pid("the original shell")?;

    let tab: WindowView = serde_json::from_str(&rig.cli(&[
        "window",
        "new",
        "--no-session",
        "--",
        "/bin/sh",
        "-c",
        &format!("{HISTORY_COMMAND}; exec /bin/sh"),
    ])?)?;
    let left = &tab.layout.blocks[0].to_string();
    fixture::until("the left shell has finished printing", || {
        Ok(rig
            .cli(&["capture", left, "--screen"])?
            .contains("last-line"))
    })?;

    let [_, row] = fixture::wait("the unopened tab", WAIT, || {
        rig.sidebar_tabs::<2>(window, 0)
    })?;
    rig.display.move_pointer(window, 80, row)?;
    let proxy = Proxy::replace(rig.endpoint())?;
    rig.display.click()?;
    let (mut host, mut desktop) = proxy.accept()?;
    drop(proxy);
    forward_until(&mut host, &mut desktop, b'r')?;
    wait_for_signal(&mut desktop, FOCUS).context("Selecting a tab before its history arrives")?;
    fixture::until("live screen before selecting", || {
        rig.has_color(window, HISTORY_MARKER, 1000)
    })?;

    rig.display.write_clipboard("untouched")?;
    rig.display.keys(&["ctrl+shift+a", "ctrl+shift+c"])?;
    fixture::until("the left pane has a selection", || {
        rig.has_color(window, [0x45, 0x41, 0x3e], 1000)
    })?;

    let split: WindowView = serde_json::from_str(&rig.cli(&[
        "window",
        "split",
        &tab.id.to_string(),
        left,
        "right",
        "--focus",
    ])?)?;
    let right_name = rig.terminal_name(split.layout.blocks[1])?;
    let right = fixture::wait("the right split has attached", WAIT, || {
        Ok(rig
            .terminals()?
            .into_iter()
            .find(|pane| pane.name == right_name && pane.attachments > 0))
    })?;
    rig.expect_shell(right.pid, "the host focused the new split")?;

    rig.display.keys(&["alt+h"])?;
    wait_for_signal(&mut desktop, FOCUS).context("Returning to the original pane")?;

    forward_until(&mut host, &mut desktop, b'd')?;
    wait_for_signal(&mut desktop, SNAPSHOT_APPLIED)?;
    assert_eq!(rig.display.read_clipboard()?, "untouched", "stale copy");

    rig.display.keys(&["ctrl+shift+c"])?;
    fixture::until("a new copy includes the original history", || {
        let text = rig.display.read_clipboard()?;
        Ok(text.contains("earliest-line") && text.contains("last-line"))
    })
}

const HISTORY_COMMAND: &str = r"echo earliest-line; seq 1 3000; printf '\033[48;2;12;207;123m                    \033[0mlast-line\n'";
const HISTORY_MARKER: [u8; 3] = [12, 207, 123];

const FOCUS: u8 = b'f';
const SNAPSHOT_APPLIED: u8 = b'g';

fn wait_for_signal(desktop: &mut UnixStream, expected: u8) -> Result<()> {
    loop {
        let (op, bytes) = frame::read_frame(&mut *desktop)
            .with_context(|| format!("Waiting for desktop signal {}", char::from(expected)))?;
        if op == expected && bytes.is_empty() {
            return Ok(());
        }
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_cancel_copy_on_alternate_screen() -> Result<()> {
    loading_history(HistoryAction::Alternate)
}

#[derive(Clone, Copy)]
enum HistoryAction {
    Copy,
    Search,
    Leave,
    Alternate,
}

fn loading_history(action: HistoryAction) -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = matches!(action, HistoryAction::Search)
        .then(|| rig.enable_accessibility())
        .transpose()?;
    let (mut app, window) = rig.open(&[])?;
    rig.shell_pid("local shell")?;

    rig.cmd(HISTORY_COMMAND)?;
    let marker = |window| rig.has_color(window, HISTORY_MARKER, 1000);
    fixture::until("the terminal displays the color marker", || marker(window))?;
    app.stop()?;

    let proxy = Proxy::try_new(&rig)?;
    let (_app, window) = rig.open(&[])?;
    let (mut host, mut desktop) = proxy.accept()?;
    drop(proxy);
    thread::sleep(Duration::from_millis(1500));
    forward_until(&mut host, &mut desktop, b'r')?;
    fixture::until("live screen before old history", || marker(window))?;

    rig.display.write_clipboard("untouched")?;
    match action {
        HistoryAction::Search => {
            rig.screenshot(Some(window), "history-live-screen.png")?;
            rig.display.keys(&["alt+y"])?;
            rig.display.type_text("?earliest", 5)?;
            rig.display.keys(&["Return", "v", "End", "y"])?;
        }
        HistoryAction::Copy | HistoryAction::Leave | HistoryAction::Alternate => {
            rig.display.keys(&["ctrl+shift+a", "ctrl+shift+c"])?;

            if matches!(action, HistoryAction::Leave) {
                rig.display.keys(&["alt+t"])?;
                rig.shell_pid("new tab")?;
                rig.palette("Previous tab")?;
                fixture::until("the selected first tab is active again", || {
                    rig.has_color(window, [0x45, 0x41, 0x3e], 1000)
                })?;
            }
        }
    }

    ensure!(
        rig.display.read_clipboard()? == "untouched",
        "Copied only the live screen"
    );

    if matches!(action, HistoryAction::Search) {
        rig.accessible(&["Loading history…"])?;
        rig.screenshot(Some(window), "history-search-pending.png")?;
    }

    if matches!(action, HistoryAction::Copy | HistoryAction::Alternate) {
        fixture::until("the selection is visible", || {
            rig.has_color(window, [0x45, 0x41, 0x3e], 1000)
        })?;

        let output: &[u8] = if matches!(action, HistoryAction::Alternate) {
            b"\x1b[?1049halternate-screen"
        } else {
            b"\r\nafter-selection\r\n"
        };
        frame::write_frame(&mut desktop, b'o', output)?;
    }

    forward_until(&mut host, &mut desktop, b'd')?;
    if matches!(action, HistoryAction::Search) {
        return rig.display.expect_clipboard("earliest-line");
    }

    if matches!(action, HistoryAction::Leave | HistoryAction::Alternate) {
        wait_for_signal(&mut desktop, SNAPSHOT_APPLIED)?;
        ensure!(
            rig.display.read_clipboard()? == "untouched",
            "Leaving the original screen did not cancel Copy"
        );

        if matches!(action, HistoryAction::Alternate) {
            return Ok(());
        }

        rig.display.keys(&["ctrl+shift+c"])?;
    }

    fixture::until("the whole selection is copied when history arrives", || {
        let copied = rig.display.read_clipboard()?;
        ensure!(!copied.contains("after-selection"), "Copied later output");
        Ok(copied.lines().any(|line| line == "earliest-line")
            && copied
                .lines()
                .filter(|s| s.parse::<u32>().is_ok())
                .eq((1..=3000).map(|n| n.to_string()))
            && copied.contains("last-line"))
    })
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

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_close_holds_input_for_the_surviving_split() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, _) = rig.open_host()?;
    let first = rig.shell_pid("first split")?;
    rig.display.keys(&["alt+Return"])?;
    let second = rig.shell_pid("second split")?;
    assert_ne!(first, second);

    let path = rig.path("after-close");
    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.palette("Close pane")?;
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&path)))?;
        ensure!(!path.exists(), "Input reached a shell before the close");
        Ok(())
    })?;
    let line = fixture::nonempty(&path, "input in the remaining split")?;
    assert_eq!(super::parse_pid(&line)?, first);
    rig.expect_shell(first, "focus after the close")?;

    rig.palette("Split pane right")?;
    let other = rig.shell_pid("another split")?;
    assert_ne!(first, other);
    let discarded = rig.path("discarded");
    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.palette("Close pane")?;
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&discarded)))?;
        rig.display.keys(&["alt+h"])
    })?;
    fixture::until("one pane left in the tab", || {
        Ok(matches!(rig.host_tabs()?.as_slice(), [tab] if tab.layout.blocks.len() == 1))
    })?;
    rig.expect_shell(first, "explicit focus after close")?;
    ensure!(!discarded.exists(), "A focus change replayed pending input");
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_undo_input() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let original = rig.shell_pid("initial shell")?;

    rig.display.keys(&["alt+t"])?;
    let pid = rig.shell_pid("second shell")?;
    ensure!(pid != original);
    let host = rig.host.as_ref().context("Missing host")?;
    let restored = || rig.has_color(window, [12, 207, 123], 500);

    let full_keystrokes = KEY_EVENT_CAPACITY / 2;
    for length in [80, 128, 129, full_keystrokes, full_keystrokes + 1] {
        let path = rig.path(&format!("undo-{length}"));
        let text = "a".repeat(length);
        rig.cmd(&format!(
            r#"printf '\033[48;2;12;207;123m                    \033[0m\n'; IFS= read -r input; echo "got:$input" > {}"#,
            fixture::shell_path(&path)
        ))?;
        fixture::until("the second tab is reading input", restored)?;

        let before = rig.host_tabs()?.len();
        rig.palette("Close tab")?;
        fixture::until("the second tab closes", || {
            Ok(rig.host_tabs()?.len() + 1 == before && !restored()?)
        })?;

        super::while_paused(host, || {
            rig.palette("Undo close")?;
            rig.display.type_text(&text, 3)?;
            Ok(())
        })?;

        fixture::until("the same shell reattaches", || {
            Ok(rig.viewers()?.get(&pid) == Some(&1) && restored()?)
        })?;

        let expected = if length <= full_keystrokes {
            rig.display.keys(&["Return"])?;
            text.as_str()
        } else {
            rig.display
                .keys(&["x", "Return", "Escape", "y", "Return"])?;
            "y"
        };
        let got = fixture::nonempty(&path, "input on the restored tab")?;
        ensure!(
            got.trim_end() == format!("got:{expected}"),
            "Partial or lost input after Undo: {got:?}"
        );
        rig.expect_shell(pid, "restored tab PID")?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_splits_a_new_tab_before_the_host_replies() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, _) = rig.open_host()?;
    let main = rig.shell_pid("host is ready")?;

    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.display.keys(&["alt+t", "alt+Return", "alt+Return"])
    })?;

    fixture::until("new tab and both dependent splits attach", || {
        Ok(rig.viewers()?.values().sum::<usize>() == 4)
    })?;
    let focused = rig.pane_shell("the last split receives input")?;
    assert_ne!(focused.pid, main);

    let tab = rig
        .host_tabs()?
        .into_iter()
        .find(|entry| entry.layout.blocks.len() == 3)
        .context("Both splits must belong to the new tab")?;
    assert_eq!(tab.layout.blocks[2], focused.block);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_close_other_panes_and_undo() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, _) = rig.open_host()?;
    let first = rig.shell_pid("original pane")?;
    rig.display.keys(&["alt+Return"])?;
    let second = rig.shell_pid("second pane")?;
    rig.display.keys(&["alt+Return"])?;
    let active = rig.pane_shell("focused pane")?;
    let pids = [first, second, active.pid];
    ensure!(first != second && ![first, second].contains(&active.pid));
    let attached = || -> Result<bool> {
        let viewers = rig.viewers()?;
        Ok(pids.iter().all(|pid| viewers.get(pid) == Some(&1)))
    };
    fixture::until("three attached shells", attached)?;
    rig.palette("Close other panes")?;
    fixture::until("only the focused pane remains in the tab", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .any(|tab| tab.layout.blocks == slice::from_ref(&active.block))
            && rig.viewers()?.values().sum::<usize>() == 1)
    })?;
    rig.expect_shell(active.pid, "focus after closing the other panes")?;
    rig.palette("Undo close")?;
    fixture::until("one Undo reattaches all three original processes", attached)?;
    let restored = rig
        .host_tabs()?
        .into_iter()
        .find(|tab| tab.layout.blocks.contains(&active.block))
        .context("Missing original tab")?;
    assert_eq!(restored.layout.blocks.len(), 3);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_undo_types_in_the_original_split() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let original = rig.shell_pid("first shell")?;
    let visible = || rig.has_color(window, [12, 207, 123], 500);
    rig.cmd(r"printf '\033[48;2;12;207;123m                    \033[0m\n'")?;
    fixture::until("Main is visible", visible)?;

    rig.display.keys(&["alt+t"])?;
    let left = rig.shell_pid("first split")?;
    rig.display.keys(&["alt+Return"])?;
    let right = rig.shell_pid("focused split")?;
    ensure!(left != right && original != right);

    let sent = rig.path("after-close-tab");
    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.palette("Close tab")?;
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&sent)))
    })?;
    let line = fixture::nonempty(&sent, "input in the remaining tab")?;
    assert_eq!(super::parse_pid(&line)?, original);
    fixture::until("the first tab is visible after close", visible)?;
    rig.expect_shell(original, "first shell is active")?;

    let received = rig.path("after-undo");
    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.palette("Undo close")?;
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&received)))
    })?;

    let actual = fixture::nonempty(&received, "the first command after Undo")?;
    assert_eq!(
        actual,
        format!("{right}\n"),
        "Undo sent input to the wrong shell"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_launches_at_the_first_visible_size_and_delivers_early_input_once() -> Result<()> {
    check_launch_size(WorkspaceConnection::Iroh)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_launches_at_the_visible_size_on_a_workspace_socket() -> Result<()> {
    check_launch_size(WorkspaceConnection::Socket)
}

#[derive(Clone, Copy)]
enum WorkspaceConnection {
    Iroh,
    Socket,
}

fn check_launch_size(connection: WorkspaceConnection) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let mut rig = Rig::try_new()?;
    fs::write(
        rig.path("pixels.py"),
        r#"import fcntl, struct, termios
rows, cols, width, height = struct.unpack("HHHH", fcntl.ioctl(0, termios.TIOCGWINSZ, bytes(8)))
assert width and height and width % cols == 0 and height % rows == 0
print(width, height)
"#,
    )?;
    let shell = rig.path("record-size");
    fs::write(
        &shell,
        r#"#!/bin/sh
set -e
python3 "$HOME/pixels.py" > "$HOME/pixels-$KADE_TERMINAL"
echo "$$ $(stty size)" > "$HOME/initial-$KADE_TERMINAL"
exec /bin/sh
"#,
    )?;
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o700))?;
    fixture::set(&mut rig.display.env, "SHELL", shell);

    rig.start_host(None)?;
    let _publisher;
    let (_app, _) = match connection {
        WorkspaceConnection::Iroh => {
            let ticket;
            (_publisher, ticket) = rig.publish(&[])?;
            rig.open(&["--iroh", ticket.trim()])?
        }
        WorkspaceConnection::Socket => rig.open_host()?,
    };
    let first = rig.shell_pid("initial managed shell")?;

    let launch = |key: &str, name: &str| -> Result<super::PaneShell> {
        let result = rig.path(name);
        super::while_paused(rig.host.as_ref().context("Missing host")?, || {
            rig.display.keys(&[key])?;
            rig.cmd(&format!("echo $$ >> {}", fixture::shell_path(&result)))
        })?;

        fixture::nonempty(&result, "early input was lost")?;
        let pane = rig.pane_shell("selected terminal after launch")?;
        assert_ne!(pane.pid, first);

        let size = rig.path(&format!("initial-{}", pane.terminal));
        let initial: super::ShellGeometry =
            fixture::nonempty(&size, "initial PTY size")?.parse()?;
        let visible = rig.shell_geometry(name)?;
        assert_eq!(initial, visible, "{name} resized after shell startup");
        let pixels = rig.path(&format!("pixels-{}", pane.terminal));
        let initial_pixels = fixture::nonempty(&pixels, "initial PTY pixels")?;
        let visible_pixels =
            rig.shell(&format!("visible-{name}"), "$(python3 ~/pixels.py)", name)?;
        assert_eq!(
            initial_pixels.trim(),
            visible_pixels.trim(),
            "{name} changed pixel size after launch"
        );
        assert_eq!(visible.pid, pane.pid);
        assert_eq!(fs::read_to_string(result)?, format!("{}\n", pane.pid));
        Ok(pane)
    };

    let anchor = launch("alt+t", "first-tab")?;
    let split = launch("alt+Return", "split")?;
    let tab = launch("alt+t", "tab")?;
    assert_ne!(anchor.pid, split.pid);
    assert_ne!(anchor.pid, tab.pid);
    assert_ne!(split.pid, tab.pid);

    let tabs = rig.host_tabs()?;
    assert!(
        tabs.iter()
            .any(|entry| entry.layout.blocks == [anchor.block, split.block])
    );
    assert!(tabs.iter().any(|entry| entry.layout.blocks == [tab.block]));
    Ok(())
}
