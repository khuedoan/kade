//! Read input from the controlling PTY after the desktop shows the requested mode.

use super::Rig;
use crate::fixture;
use anyhow::{Context as _, Result, bail, ensure};
use image::RgbImage;
use nix::sys::termios::{self, SetArg};
use nix::unistd;
use std::path::Path;
use std::{env, fs, io, process};

pub(crate) fn probe(output: &Path) -> Result<()> {
    use std::io::Write as _;

    let mode = env::var("KADE_TEST_TTY_MODE")?;
    let (enter, leave) = match mode.as_str() {
        "text" => ("", ""),
        "focus" => ("\x1b[?1004h", "\x1b[?1004l"),
        "focus-mouse" => (
            "\x1b[?1004h\x1b[?1002h\x1b[?1006h",
            "\x1b[?1004l\x1b[?1002l\x1b[?1006l",
        ),
        "events" => ("\x1b[>3u", "\x1b[<u"),
        "associated" => ("\x1b[>31u", "\x1b[<u"),
        "mouse" => ("\x1b[?1002h\x1b[?1006h", "\x1b[?1006l\x1b[?1002l"),
        "pixels" => ("\x1b[?1000h\x1b[?1016h", "\x1b[?1016l\x1b[?1000l"),
        "alternate" => (
            "\x1b[?1049h\x1b[?1007h\x1b[?1h",
            "\x1b[?1l\x1b[?1007l\x1b[?1049l",
        ),
        _ => bail!("Unknown input mode {mode}"),
    };

    let input = io::stdin();
    let mut out = io::stdout().lock();
    let saved = termios::tcgetattr(&input)?;
    let mut raw = saved.clone();
    termios::cfmakeraw(&mut raw);
    termios::tcsetattr(&input, SetArg::TCSANOW, &raw)?;

    let result = (|| -> Result<()> {
        out.write_all(enter.as_bytes())?;

        if matches!(mode.as_str(), "events" | "associated") {
            out.write_all(b"\x1b[?u")?;
            out.flush()?;

            let mut reply = Vec::new();
            while reply.last() != Some(&b'u') {
                ensure!(fixture::readable(&input, 4000)?, "No Kitty mode reply");
                let mut byte = [0];
                ensure!(
                    unistd::read(&input, &mut byte)? == 1,
                    "PTY closed during Kitty query"
                );
                reply.push(byte[0]);
                ensure!(reply.len() <= 20, "Invalid Kitty mode reply {reply:?}");
            }

            let flags = if mode == "events" { 3 } else { 31 };
            ensure!(
                reply == format!("\x1b[?{flags}u").as_bytes(),
                "Kitty mode reply is {reply:?}"
            );
        }

        out.write_all(b"\x1b[2J\x1b[6;7H\x1b[48;2;125;37;119m \x1b[10;17H\x1b[48;2;97;155;70m ")?;
        out.write_all(b"\x1b[2;2H\x1b[48;2;17;198;93m        \x1b[0m")?;
        out.flush()?;

        let mut payload = Vec::new();
        while fixture::readable(&input, if payload.is_empty() { 4000 } else { 1000 })? {
            let mut buf = [0; 4096];
            let count = unistd::read(&input, &mut buf)?;
            if count == 0 {
                break;
            }

            payload.extend_from_slice(&buf[..count]);
        }

        fs::write(output, payload)?;
        Ok(())
    })();

    let reset = out.write_all(leave.as_bytes()).and_then(|()| out.flush());
    termios::tcsetattr(&input, SetArg::TCSANOW, &saved)?;
    reset?;

    result
}

const PREEDIT_THEME: &str =
    r##"return { theme = { mode = "dark", dark = { selection = "#ed0477" } } }"##;

impl Rig {
    fn unselected_preedit(&self, window: u64) -> Result<usize> {
        let frame = self.pixels(window)?;
        let (left, row, _) = frame
            .enumerate_pixels()
            .find(|(_, _, pixel)| pixel.0 == [17, 198, 93])
            .context("Missing input marker")?;

        Ok((left..frame.width())
            .filter(|&x| frame.get_pixel(x, row).0 == [237, 4, 119])
            .count())
    }

    pub(super) fn capture_input(
        &self,
        window: u64,
        mode: &str,
        send: impl FnOnce() -> Result<()>,
    ) -> Result<Vec<u8>> {
        let captured = self.path(&format!("{mode}-input"));
        let errors = self.path(&format!("{mode}-errors"));
        let test = format!("/proc/{}/exe", process::id());
        self.cmd(&format!(
            "KADE_TEST_TTY_MODE={mode} KADE_TEST_TTY_OUTPUT={} {test} --ignored --exact tty_probe_child --nocapture 2> {} && printf '\\033[2J\\033[H\\033[48;2;17;140;233m        \\033[0m\\n'",
            fixture::shell_path(&captured),
            fixture::shell_path(&errors),
        ))?;

        let marker = |color| {
            let error = fs::read_to_string(&errors).unwrap_or_default();
            ensure!(error.is_empty(), "{mode} probe failed: {}", error.trim());
            self.has_color(window, color, 500)
        };

        fixture::until("terminal input mode active", || marker([17, 198, 93]))?;
        send()?;
        fixture::until("shell has left input mode", || marker([17, 140, 233]))?;

        Ok(fs::read(captured)?)
    }
}

pub(super) fn cell(frame: &RgbImage, color: [u8; 3]) -> Result<(u32, u32)> {
    let mut pixels = frame.enumerate_pixels().filter(|(_, _, p)| p.0 == color);
    let (left, top, _) = pixels.next().context("Missing terminal cell")?;
    let (right, bottom, _) = pixels.last().context("Incomplete terminal cell")?;
    Ok((left.midpoint(right), top.midpoint(bottom)))
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pixel_mouse_follows_the_host_grid_after_zoom() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let initial = rig.fitted_shell("initial")?;

    for zoom in [false, true] {
        if zoom {
            rig.display.keys(&["ctrl+equal", "ctrl+equal"])?;
            fixture::until("a larger font gives the same shell fewer columns", || {
                let after = rig.shell_geometry("zoomed")?;
                ensure!(after.pid == initial.pid);
                Ok(after.size.columns < initial.size.columns)
            })?;
        }

        let bytes = rig.capture_input(window, "pixels", || {
            let (x, y) = cell(&rig.pixels(window)?, [125, 37, 119])?;
            rig.display.move_pointer(window, x, y)?;
            rig.display.click()
        })?;

        let report = String::from_utf8(bytes)?;
        let (press, release) = report.split_once('M').context("missing pixel press")?;
        ensure!(release == format!("{press}m"), "{report:?}");
        let (x, y) = press
            .strip_prefix("\x1b[<0;")
            .and_then(|s| s.split_once(';'))
            .context("missing pixel coordinates")?;

        let (width, height) = if zoom { (9, 17) } else { (7, 14) };
        ensure!(
            (6 * width..7 * width).contains(&x.parse::<u32>()?),
            "{report:?}"
        );
        ensure!(
            (5 * height..6 * height).contains(&y.parse::<u32>()?),
            "{report:?}"
        );
    }

    ensure!(rig.shell_geometry("after")?.pid == initial.pid);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_application_input() -> Result<()> {
    // The Wayland backend scales finger motion by three. Cross the default
    // 19-pixel row boundary even when the compositor rounds the delta.
    const LINE: f64 = 19.1 / 3.;

    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let pid = rig.shell_pid("active shell")?;
    assert_eq!(
        rig.shell(
            "terminal-env",
            r#""$TERM/$COLORTERM/$TERM_PROGRAM""#,
            "terminal capabilities"
        )?,
        "xterm-256color/truecolor/Kade\n"
    );

    let display = &rig.display;

    let mouse = rig.capture_input(window, "mouse", || {
        let frame = rig.pixels(window)?;
        let (x, y) = cell(&frame, [125, 37, 119])?;
        display.move_pointer(window, x, y)?;
        display.press()?;

        let (x, y) = cell(&frame, [97, 155, 70])?;
        display.move_pointer(window, x, y)?;
        display.release()?;

        display.scroll_vertical(-LINE)?;
        display.scroll_vertical(LINE)
    })?;
    assert_eq!(
        String::from_utf8(mouse)?,
        "\x1b[<0;7;6M\x1b[<32;17;10M\x1b[<0;17;10m\x1b[<64;17;10M\x1b[<65;17;10M"
    );

    let alternate = rig.capture_input(window, "alternate", || {
        display.scroll_vertical(-2. * LINE)?;
        display.scroll_vertical(LINE)
    })?;
    assert_eq!(String::from_utf8(alternate)?, "\x1bOA\x1bOA\x1bOB");

    let composed = rig.capture_input(window, "associated", || {
        display.keys_with_delay(&["dead_acute", "e"], 70)
    })?;
    assert_eq!(String::from_utf8(composed)?, "\x1b[0;1;233u");

    assert_eq!(rig.shell_pid("normal input after raw modes")?, pid);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_reports_focus_only_to_a_terminal_that_requests_it() -> Result<()> {
    for hosted in [false, true] {
        let rig = if hosted {
            Rig::with_host()?
        } else {
            Rig::try_new()?
        };
        let (_app, window) = if hosted {
            rig.open_host()?
        } else {
            rig.open(&["--local"])?
        };
        let shell = rig.shell_pid("the first tab")?;

        let d = &rig.display;
        d.keys(&["alt+t"])?;
        rig.wait_for_tabs(2)?;
        ensure!(rig.shell_pid("the second tab")? != shell);
        d.keys(&["alt+1"])?;
        rig.expect_shell(shell, "back on the first tab")?;

        for (mode, expected) in [("focus", b"\x1b[O\x1b[Ix".as_slice()), ("text", b"x")] {
            let bytes = rig.capture_input(window, mode, || {
                let visible = || rig.has_color(window, [17, 198, 93], 500);
                d.keys(&["alt+2"])?;
                fixture::until("the first tab lost focus", || Ok(!visible()?))?;
                d.keys(&["alt+1"])?;
                fixture::until("the first tab regained focus", visible)?;
                d.keys(&["x"])
            })?;
            assert_eq!(bytes, expected, "hosted={hosted}, mode={mode}");
        }

        rig.palette("Split pane right")?;
        let right = rig.shell_pid("right pane")?;
        d.keys(&["alt+h"])?;
        rig.expect_shell(shell, "left pane")?;

        let bytes = rig.capture_input(window, "focus-mouse", || {
            let (x, y) = cell(&rig.pixels(window)?, [125, 37, 119])?;
            d.keys(&["alt+l"])?;
            rig.expect_shell(right, "the right pane has focus")?;
            d.move_pointer(window, x, y)?;
            d.click()
        })?;
        assert_eq!(
            String::from_utf8(bytes)?,
            "\x1b[O\x1b[I\x1b[<0;7;6M\x1b[<0;7;6m",
            "focus must reach the editor before the click, hosted={hosted}"
        );
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_key_release_reaches_the_shell_with_a_picker_open() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let shell = rig.shell_pid("the original shell")?;
    let display = &rig.display;

    let bytes = rig.capture_input(window, "events", || {
        display.hold_key(b'a', || display.send_key("alt+p"))?;
        fixture::until("the command picker has focus", || {
            rig.picker_has_selection(window, 70)
        })?;
        display.keys(&["Escape"])
    })?;

    assert_eq!(bytes, b"a\x1b[97;1:3u");
    rig.expect_shell(shell, "typing returns to the same shell after Escape")
}
