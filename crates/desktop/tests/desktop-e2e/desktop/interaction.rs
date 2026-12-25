use super::{ACCENT, Rig, rgb};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use kade_protocol::api::activity::PaneActivity;
use kade_protocol::frame;
use std::net::Shutdown;
use std::os::unix::fs as unix;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::{fs, io, thread};

impl Rig {
    pub(super) fn pixels(&self, window: u64) -> Result<image::RgbImage> {
        self.display.pixels(self.display.geometry(window)?)
    }

    pub(super) fn sidebar_tabs<const N: usize>(
        &self,
        window: u64,
        selected: usize,
    ) -> Result<Option<[u32; N]>> {
        let frame = self.pixels(window)?;

        // Program icons and pane maps have the same left border.
        let icon = |y| frame.get_pixel(20, y).0 == [0x30, 0x30, 0x30];
        let rows = (1..frame.height() - 5)
            .filter(|&y| !icon(y - 1) && (y..=y + 5).all(icon))
            .map(|y| y + 5)
            .collect::<Vec<_>>();
        let Ok(tabs) = <[u32; N]>::try_from(rows) else {
            return Ok(None);
        };

        let matches = tabs.iter().enumerate().all(|(index, &y)| {
            (frame.get_pixel(16, y).0 == [0x39, 0x39, 0x39]) == (index == selected)
        });
        Ok(matches.then_some(tabs))
    }

    pub(super) fn has_color(&self, window: u64, color: [u8; 3], count: usize) -> Result<bool> {
        Ok(self
            .pixels(window)?
            .pixels()
            .filter(|p| p.0 == color)
            .take(count)
            .count()
            == count)
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_prompt_navigation() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let pid = rig.shell_pid("initial shell")?;

    rig.cmd(r"for c in 45 90 135; do printf '\033]133;A\007\033[48;2;23;70;%sm  marked prompt  \033[0m\033]133;B\007\033]133;C\007\n' $c; seq 1 100; printf '\033]133;D;0\007'; done; printf '\033[48;2;23;70;180m    live    \033[0m\n'")?;
    fixture::until("live output after the marked prompts", || {
        rig.has_color(window, [23, 70, 180], 600)
    })?;

    for (key, color) in [
        ("alt+Up", 135),
        ("alt+Up", 90),
        ("alt+Up", 45),
        ("alt+Down", 90),
        ("alt+Down", 135),
        ("alt+Down", 180),
    ] {
        rig.display.keys(&[key])?;
        fixture::until(&format!("{key} moves to marker {color}"), || {
            rig.has_color(window, [23, 70, color], 600)
        })?;
    }

    rig.expect_shell(pid, "input at the live prompt")?;
    Ok(())
}

pub(super) fn activity(rig: &Rig) -> Result<Vec<PaneActivity>> {
    use kade_protocol::api::framing::{ACTIVITY_CATALOG, CATALOG_SUBSCRIBE};

    let mut stream = UnixStream::connect(rig.endpoint())?;
    stream.set_read_timeout(Some(WAIT))?;
    frame::write_frame(&mut stream, CATALOG_SUBSCRIBE, ACTIVITY_CATALOG)?;

    let mut rows = Vec::new();
    loop {
        match frame::read_frame(&mut stream)? {
            (b'm' | b'z', _) => (),
            (b'a', data) => rows.push(serde_json::from_slice(&data)?),
            (b'x', _) => return Ok(rows),
            (op, _) => anyhow::bail!("Unexpected activity frame {op}"),
        }
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_activity_follows_reports_and_focus() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let first = rig.shell_pid("initial local shell")?;

    rig.cmd(r"printf '\033]7501;state=blocked:app=Build:kind=question:msg=UmVhZHk/\007'")?;
    rig.display.keys(&["alt+t"])?;
    assert_ne!(rig.shell_pid("another local tab")?, first);

    rig.palette("Activity by priority")?;
    rig.display.type_text("blocked question Ready", 4)?;
    fixture::until("the local question is selected", || {
        rig.picker_has_selection(window, 140)
    })?;
    rig.display.keys(&["Return"])?;
    assert_eq!(rig.shell_pid("the reporting shell")?, first);

    let done = rig.path("done");
    rig.cmd(&format!(
        r"while ! test -f {}; do sleep 0.02; done; printf '\033]133;A\007'",
        fixture::shell_path(&done)
    ))?;

    rig.palette("Activity by session")?;
    fixture::until("the local report is still present", || {
        rig.picker_has_selection(window, 140)
    })?;

    fs::write(done, [])?;
    fixture::until("the open list clears at a prompt", || {
        Ok(!rig.picker_has_selection(window, 140)?)
    })?;

    rig.display.keys(&["Escape"])?;
    assert_eq!(rig.shell_pid("the shell after clearing activity")?, first);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_activity_order() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    rig.shell_pid("initial shell")?;

    for (session, state) in [("Alpha", "working"), ("Zulu", "blocked")] {
        rig.cli(&["session", "new", session])?;
        let tab = rig.session_tab(session)?;
        rig.cli(&[
            "send",
            "--submit",
            &tab.layout.blocks[0].to_string(),
            &format!(
                r"export CHECK={session}; printf '\033]7501;state={state}:app=Test{session}\007'"
            ),
        ])?;
    }

    fixture::until("both programs report activity", || {
        let rows = activity(&rig)?;
        Ok(["Alpha", "Zulu"]
            .iter()
            .all(|name| rows.iter().any(|row| row.session.as_deref() == Some(name))))
    })?;

    for (command, expected) in [
        ("Activity by priority", "Zulu"),
        ("Activity by session", "Alpha"),
        ("Activity by priority", "Zulu"),
    ] {
        rig.palette(command)?;

        fixture::until("a program is selected", || {
            rig.picker_has_selection(window, 140)
        })?;

        rig.display.keys(&["Return"])?;
        let selected = rig.shell("active-session", "$CHECK", "selected program shell")?;
        ensure!(
            selected.trim() == expected,
            "{command} selected {selected:?}, expected {expected}"
        );
    }

    Ok(())
}

struct Link {
    desktop: UnixStream,
    host: UnixStream,
}

impl Link {
    fn intercept(path: &Path, upstream: PathBuf) -> Result<thread::JoinHandle<Result<Self>>> {
        use kade_protocol::terminal::{ATTACH, BOUND, WATCH};

        let listener = UnixListener::bind(path)?;
        Ok(thread::spawn(move || {
            loop {
                ensure!(
                    fixture::readable(&listener, 12000)?,
                    "Missing terminal connection"
                );

                let (mut desktop, _) = listener.accept()?;
                desktop.set_read_timeout(Some(WAIT))?;
                let (op, request) = frame::read_frame(&mut desktop)?;
                desktop.set_read_timeout(None)?;

                let mut host = UnixStream::connect(&upstream)?;
                frame::write_frame(&mut host, op, &request)?;
                let link = Self { desktop, host };

                if matches!(op, BOUND | ATTACH | WATCH) {
                    return Ok(link);
                }

                link.relay()?;
            }
        }))
    }

    fn relay(self) -> Result<UnixStream> {
        let stream = self.desktop.try_clone()?;

        for (mut source, mut sink) in [
            (self.desktop.try_clone()?, self.host.try_clone()?),
            (self.host, self.desktop),
        ] {
            thread::spawn(move || {
                let copied = io::copy(&mut source, &mut sink);
                let closed = sink.shutdown(Shutdown::Write);

                if let Err(error) = copied.and(closed)
                    && !matches!(
                        error.kind(),
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::NotConnected
                    )
                {
                    eprintln!("Test relay failed. {error}");
                }
            });
        }

        Ok(stream)
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_request_control_during_initial_snapshot() -> Result<()> {
    use kade_protocol::terminal::PaneController;

    let desk = Rig::with_host()?;
    let (_owner, original) = desk.open_host()?;
    let pid = desk.attached_shell()?;
    desk.expect_shell(pid, "original desktop")?;

    desk.palette("Take pane control")?;
    let owner = fixture::wait("desktop owns the shell", WAIT, || {
        Ok(desk
            .control_status()?
            .controller
            .filter(|holder| matches!(holder, PaneController::Explicit { .. })))
    })?;

    let laptop = Rig::try_new()?;
    let endpoint = laptop.path("tty.sock");
    let proxy = Link::intercept(&endpoint, desk.endpoint())?;
    let dir = endpoint
        .parent()
        .and_then(Path::to_str)
        .context("Invalid proxy path")?;

    let (_app, window) = laptop.open(&["--host-dir", dir])?;
    let stream = proxy.join().expect("socket proxy")?;
    fs::remove_file(&endpoint)?;
    unix::symlink(desk.endpoint(), &endpoint)?;
    fixture::until("both desktops attached", || {
        Ok(desk.viewers()?.get(&pid) == Some(&2))
    })?;

    laptop.display.keys(&["alt+p"])?;
    laptop.display.type_text("Request pane control", 5)?;
    fixture::until("the request is available while connecting", || {
        laptop.picker_has_selection(window, 70)
    })?;

    laptop.display.keys(&["Return"])?;
    fixture::until("the request was accepted before the initial screen", || {
        Ok(!laptop.picker_has_selection(window, 70)?)
    })?;
    ensure!(
        desk.control_status()?.waiting.is_empty(),
        "Requested control before seeing a screen"
    );

    let _stream = stream.relay()?;
    fixture::until("the pending request reached the host", || {
        let status = desk.control_status()?;
        ensure!(
            status.controller == Some(owner),
            "Request displaced the owner"
        );
        Ok(status.waiting.len() == 1)
    })?;

    let bytes = desk.capture_input(original, "focus", || {
        fixture::until("the waiting viewer sees the editor", || {
            laptop.has_color(window, [17, 198, 93], 500)
        })?;

        desk.palette("Release pane control")?;
        fixture::until("laptop takes its turn", || {
            let status = desk.control_status()?;
            Ok(
                matches!(status.controller, Some(PaneController::Explicit { .. }))
                    && status.controller != Some(owner),
            )
        })
    })?;

    assert_eq!(
        bytes, b"\x1b[I",
        "gain focus on handoff without a keystroke"
    );
    laptop.expect_shell(pid, "same shell after control")?;

    Ok(())
}
