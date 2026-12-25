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
