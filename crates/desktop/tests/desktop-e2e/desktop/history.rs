use super::Rig;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use nix::unistd::Pid;
use std::ops::Range;
use std::time::Duration;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_partial_scroll_and_history_thumb() -> Result<()> {
    history_thumb(false)?;
    history_thumb(true)
}

fn find_thumb(frame: &image::RgbImage, right: u32, rows: Range<u32>) -> Option<(u32, u32)> {
    for x in (right - 20..right - 4).rev() {
        let bright: Vec<_> = rows
            .clone()
            .filter(|&y| {
                frame
                    .get_pixel(x, y)
                    .0
                    .into_iter()
                    .all(|channel| channel > 85)
            })
            .collect();

        if bright.len() > 20 {
            return Some((x - 2, bright[bright.len() / 2]));
        }
    }

    None
}

fn history_thumb(floating: bool) -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let d = &rig.display;
    d.resize(window, 1120, 720)?;
    let rect = d.geometry(window)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;

    let (left, right, bottom_edge) = if floating {
        rig.shell_pid("initial shell")?;
        rig.palette("Split pane right")?;
        rig.shell_pid("second shell")?;
        rig.palette("Float or dock pane")?;

        let x = u32::midpoint(sidebar, rect.width);
        let left = sidebar + (rect.width - sidebar) / 5;
        let top = rect.height / 7;
        fixture::until("the initial floating pane", || {
            Ok(rig.pixels(window)?.get_pixel(x, top).0 == super::FLOAT_EDGE)
        })?;

        (
            left,
            left + (rect.width - sidebar) * 3 / 5,
            top + rect.height * 2 / 3,
        )
    } else {
        (sidebar, rect.width, rect.height - 8)
    };

    let x = left + 60;
    let pid = rig.shell_pid("shell ready")?;
    rig.cmd(r"printf '\033[2J\033[3J\033[H\033[?25l\033[48;2;49;93;123m'; yes '                             history' | head -n 160; printf '\033[0m\033[2J\033[H\033[48;2;129;92;61m\033[30X\033[0m'; IFS= read -r value; printf '\033[?25h'")?;

    let blue = [49, 93, 123];
    let brown = [129, 92, 61];
    let first = fixture::wait("the latest output", WAIT, || {
        let image = rig.pixels(window)?;
        Ok((0..image.height()).find(|&y| image.get_pixel(x, y).0 == brown))
    })?;
    let thumb = |frame: &image::RgbImage| find_thumb(frame, right, first..bottom_edge - 2);

    d.move_pointer(window, x, 340)?;
    d.scroll_vertical(-2.)?;
    fixture::until("a six-pixel strip of the preceding row", || {
        let image = rig.pixels(window)?;
        Ok(image.get_pixel(x, first + 5).0 == blue && image.get_pixel(x, first + 6).0 == brown)
    })?;

    let (track, bottom) = fixture::wait("the history thumb", WAIT, || {
        Ok(thumb(&rig.pixels(window)?))
    })?;
    rig.screenshot(
        Some(window),
        if floating {
            "partial-float.png"
        } else {
            "partial-scroll.png"
        },
    )?;

    d.move_pointer(window, track, bottom)?;
    d.press()?;
    d.move_pointer(window, track, first)?;
    fixture::until("history moves while the thumb is held", || {
        Ok(rig.pixels(window)?.get_pixel(x, first + 80).0 == blue)
    })?;
    d.release()?;

    let (track, top) = fixture::wait("the thumb at the top", WAIT, || {
        Ok(thumb(&rig.pixels(window)?).filter(|(_, y)| *y < first + 120))
    })?;

    if !floating {
        rig.screenshot(Some(window), "history-thumb.png")?;
        d.move_pointer(window, track, top)?;
        d.press()?;
        d.keys(&["alt+t"])?;
        fixture::until("a new tab hides the original history", || {
            Ok(rig.pixels(window)?.get_pixel(x, first + 80).0 != blue)
        })?;

        d.move_pointer(window, track - 60, 700)?;
        d.release()?;
        d.keys(&["alt+1"])?;
        fixture::until("the hidden terminal stayed at the top", || {
            let frame = rig.pixels(window)?;
            Ok(frame.get_pixel(x, first + 80).0 == blue && thumb(&frame).is_none())
        })?;
    }

    d.move_pointer(window, track, top)?;
    fixture::until("hover reveals the thumb", || {
        Ok(thumb(&rig.pixels(window)?).is_some())
    })?;

    d.press()?;
    d.move_pointer(window, track - 60, bottom_edge - 2)?;
    d.release()?;
    fixture::until("the thumb returns to live output and fades", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(x, first).0 == brown && thumb(&frame).is_none())
    })?;

    d.keys(&["Return"])?;
    rig.expect_shell(pid, "same shell after the drag")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_copy_motions() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let pid = rig.shell_pid("initial shell")?;

    rig.cmd(concat!(
        r"printf '\033[2J\033[H\033[48;2;40;111;188m  abc:123 one\033[0m\r\n",
        r"  def:456 two\r\n\r\n  ghi:789 three\033[H'; read line",
    ))?;
    fixture::until("a line with words and punctuation", || {
        rig.has_color(window, [40, 111, 188], 1)
    })?;

    let cases: &[(&[&str], &str)] = &[
        (&["^", "v", "e", "y"], "abc"),
        (&["w", "v", "E", "y"], "abc:123"),
        (&["2", "w", "D"], ":123 one"),
        (&["$", "b", "D"], "one"),
        (&["End", "B", "D"], "one"),
        (&["f", ":", "t", "o", "b", "D"], "123 one"),
        (&["End", "F", ":", "D"], ":123 one"),
        (&["$", "T", ":", "D"], "123 one"),
        (&["j", "V", "y"], "  def:456 two"),
        (&["^", "ctrl+v", "2", "l", "j", "y"], "abc\ndef"),
        (&["j", "w", "shift+Right", "shift+Right", "Return"], "def"),
        (&["}", "j", "w", "D"], "ghi:789 three"),
        (&["3", "j", "{", "k", "W", "D"], "def:456 two"),
        (&["j", "f", "Escape", "2", "l", "D"], "def:456 two"),
        (&["j", "f", ":", "k", "0", ";", "D"], ":123 one"),
        (&["w", "f", ":", "$", ",", "D"], ":123 one"),
    ];

    for &(keys, expected) in cases {
        let sentinel = format!("Waiting for {keys:?}");
        rig.display.write_clipboard(&sentinel)?;
        rig.display.expect_clipboard(&sentinel)?;

        rig.display.keys(&["alt+y"])?;
        rig.display.keys_with_delay(keys, 12)?;
        rig.display
            .expect_clipboard(expected)
            .with_context(|| format!("Copy motion {keys:?}"))?;
    }

    rig.display.keys(&["Return"])?;
    rig.expect_shell(pid, "return to shell")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_find_keeps_the_pty_size_in_both_splits() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let left = rig.pane_shell("first shell")?;
    rig.palette("Split pane right")?;
    let right = rig.pane_shell("second shell")?;
    assert_ne!(left.terminal, right.terminal);

    let sizes = |stage: &str| -> Result<Vec<String>> {
        [left.terminal.as_str(), right.terminal.as_str()]
            .into_iter()
            .enumerate()
            .map(|(i, pane)| {
                let file = rig.path(&format!("grid-{stage}-{i}"));
                let measure = format!("stty size > {}", fixture::shell_path(&file));
                rig.cli(&["send", "--submit", pane, &measure])?;
                fixture::nonempty(&file, "PTY reports its size")
            })
            .collect()
    };

    let before = sizes("before")?;
    rig.cmd("echo lighthouse")?;

    rig.display.keys(&["ctrl+shift+f"])?;
    rig.display.type_text("lighthouse", 8)?;
    rig.display.keys(&["ctrl+a", "ctrl+c"])?;
    rig.display.expect_clipboard("lighthouse")?;
    rig.screenshot(Some(window), "terminal-find-split.png")?;
    let during = sizes("during")?;

    rig.display.keys(&["Escape"])?;
    let after = sizes("after")?;
    ensure!(
        before == during && during == after,
        "Find resized the PTYs from {before:?} to {during:?}, then {after:?}"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_copy_search() -> Result<()> {
    let rig = Rig::try_new()?;
    let (app, window) = rig.open(&[])?;
    rig.wait_for_host(window, "This computer")?;

    rig.cmd(concat!(
        r"echo needle-42 older; seq -f 'scrollback filler %g' 1 10000; ",
        r"echo needle-42 middle; seq -f 'scrollback filler %g' 10001 20000; ",
        r"printf 'needle-42 newer\r\n\033[48;2;32;160;96m  \033[0m\r'; read line",
    ))?;
    fixture::wait(
        "the terminal displays the end of the 20,000-line search fixture",
        Duration::from_secs(45),
        || Ok(rig.has_color(window, [32, 160, 96], 1)?.then_some(())),
    )?;

    rig.display.keys(&["alt+y"])?;
    rig.display.type_text("?", 8)?;
    rig.display.type_text("needle-4", 8)?;

    let sentinel = "waiting for Copy Mode selection";
    rig.display.write_clipboard(sentinel)?;
    rig.display.expect_clipboard(sentinel)?;

    super::while_paused(&app, || {
        rig.display
            .keys_with_delay(&["2", "Return", "n", "n", "v", "End", "y"], 0)
    })?;
    rig.display
        .expect_clipboard("needle-42 older")
        .context("Copy Mode search repeats backward and copies from the match")?;

    rig.display.keys(&["alt+y"])?;
    rig.display.type_text("?needle-42", 8)?;
    super::while_paused(&app, || {
        rig.display
            .keys_with_delay(&["x", "Return", "BackSpace"], 0)
    })?;
    fixture::until(
        "Backspace corrects the query after a queued search finds no matches",
        || {
            rig.display.keys(&["ctrl+a", "ctrl+c"])?;
            Ok(rig
                .display
                .read_clipboard()
                .is_ok_and(|value| value == "needle-42"))
        },
    )?;
    rig.display.keys(&["Escape", "Escape", "Return"])?;

    rig.cmd("printf '\\033[2J\\033[H\\033[48;2;40;111;188m  a:x:b:c\\033[0m\\r'; read line")?;
    fixture::until("the character-find line is visible", || {
        let pixels = rig.pixels(window)?;
        Ok(pixels.pixels().any(|pixel| pixel.0 == [40, 111, 188]))
    })?;

    rig.display
        .keys(&["alt+y", "Home", "2", "f", ":", "shift+d"])?;
    rig.display.expect_clipboard(":b:c")?;

    rig.display
        .keys(&["alt+y", "Home", "t", ":", ";", "v", "End", "o", "h", "y"])?;
    rig.display.expect_clipboard(":x:b:c")?;
    rig.display.keys(&["Return"])?;

    rig.cmd(concat!(
        r"printf '\033[2J\033[H\033[48;2;27;144;181m  \033[0mfirst har\142or\r\n",
        r"\033[48;2;83;91;193m  \033[0msecond har\142or\r\n'",
    ))?;
    let first = [27, 144, 181];
    let second = [83, 91, 193];
    fixture::until("both lines of the Find fixture are visible", || {
        rig.has_color(window, second, 1)
    })?;

    let highlight = || -> Result<_> {
        let image = rig.pixels(window)?;
        Ok(image
            .rows()
            .take(200)
            .find(|row| row.clone().any(|pixel| pixel.0 == super::SELECTION))
            .and_then(|row| row.map(|p| p.0).find(|p| *p == first || *p == second)))
    };

    rig.display.keys(&["ctrl+shift+f"])?;
    super::while_paused(&app, || {
        rig.display.type_text("harbor", 0)?;
        rig.display.send_key("Return")
    })?;
    fixture::until("queued Enter visits the older match", || {
        Ok(highlight()? == Some(first))
    })?;

    rig.display.keys(&["shift+Return"])?;
    fixture::until("Shift+Enter returns to the newer match", || {
        Ok(highlight()? == Some(second))
    })?;

    rig.display
        .move_pointer(window, rig.display.geometry(window)?.width - 35, 25)?;
    rig.display.click()?;
    rig.display.keys(&["Escape", "ctrl+shift+f", "Return"])?;
    ensure!(
        highlight()? == Some(second),
        "An empty Find resumed the previous search after opening pane actions"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_reconnect_build_history() -> Result<()> {
    let rig = Rig::with_host()?;
    let (app, _) = rig.open_host()?;
    let pid = rig.shell_pid("shell is ready")?;

    drop(app);
    fixture::until("original viewer disconnected", || {
        Ok(rig.viewers()?.get(&pid) == Some(&0))
    })?;

    rig.detached_build()?;
    let (_app, window) = rig.open_host()?;
    rig.check_build_history(window, pid)
}

fn check_build_lines(contents: &str) -> Result<()> {
    let mut lines = contents.lines().filter(|line| line.starts_with("log-"));

    for n in 1..=10000 {
        let actual = lines.next();
        ensure!(
            actual
                == Some(
                    format!("log-{n:06} compiling package abcdefghijklmnopqrstuvwxyz").as_str()
                ),
            "Expected log line {n}, got {actual:?} in {} bytes",
            contents.len()
        );
    }

    ensure!(lines.next().is_none(), "Duplicate build output");

    Ok(())
}

impl Rig {
    pub(super) fn detached_build(&self) -> Result<()> {
        let log = concat!(
            "echo start-build first; seq -f 'log-%06g compiling package abcdefghijklmnopqrstuvwxyz' 1 5000; ",
            "echo middle-build warning; seq -f 'log-%06g compiling package abcdefghijklmnopqrstuvwxyz' 5001 10000; ",
            "echo end-build done",
        );

        self.cli(&["send", "--submit", "main", log])?;
        fixture::until("detached build finished", || {
            Ok(self
                .cli(&["capture", "main", "--screen"])?
                .lines()
                .any(|line| line == "end-build done"))
        })?;

        check_build_lines(&self.cli(&["capture", "main"])?).context("CLI capture")
    }

    pub(super) fn check_build_history(&self, window: u64, pid: Pid) -> Result<()> {
        self.expect_shell(pid, "the new viewer keeps the shell after a long build")?;

        self.display.keys(&["ctrl+shift+a"])?;
        fixture::until("Select All highlights the reattached screen", || {
            self.has_color(window, super::SELECTION, 4000)
        })?;
        self.screenshot(Some(window), "build-history-selected.png")?;

        self.display.keys(&["ctrl+shift+c"])?;
        let mut last = None;
        let contents = fixture::wait("the complete build log on the clipboard", WAIT, || {
            match self.display.read_clipboard() {
                Ok(text) if text.contains("end-build done") => return Ok(Some(text)),
                other => last = Some(other.map(|text| text.len())),
            }

            Ok(None)
        })
        .with_context(|| format!(
            "Clipboard byte count {last:?}, selected {:?}, focused window {:?}, expected {window}",
            self.has_color(window, super::SELECTION, 4000), self.display.focused()
        ))?;
        check_build_lines(&contents).context("Clipboard after reconnect")?;

        for expected in [
            "start-build first",
            "middle-build warning",
            "end-build done",
        ] {
            self.display.keys(&["alt+y"])?;
            let (needle, _) = expected.split_once(' ').unwrap();
            self.display.type_text(&format!("?{needle}"), 8)?;
            self.display.keys(&["Return", "v", "End"])?;

            if self.screenshots.is_some() {
                fixture::until("the matched build line is selected", || {
                    self.has_color(window, super::SELECTION, 500)
                })?;
                self.screenshot(Some(window), &format!("history-{needle}.png"))?;
            }

            self.display.keys(&["y"])?;
            self.display.expect_clipboard(expected)?;
        }

        Ok(())
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_scroll_distances() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let initial = rig.fitted_shell("initial terminal size")?;
    let half = u8::try_from(initial.size.rows.div_ceil(2))?;

    rig.cmd(concat!(
        r"printf '\033[H\033[2J\033[3J'; ",
        r#"for i in $(seq 1 180); do printf '\033[48;2;23;70;%sm                    \033[0m\n' "$i"; done"#
    ))?;
    fixture::until("the final line is visible", || {
        rig.has_color(window, [23, 70, 180], 600)
    })?;

    for (command, first) in [
        ("Scroll to top", 1),
        ("Scroll down one line", 2),
        ("Scroll down half a page", 2 + half),
        ("Scroll up one line", 1 + half),
        ("Scroll up half a page", 1),
    ] {
        rig.palette(command)?;
        fixture::until(command, || {
            let frame = rig.pixels(window)?;
            let top = frame.pixels().find_map(|pixel| match pixel.0 {
                [23, 70, row @ 1..=180] => Some(row),
                _ => None,
            });
            Ok(top == Some(first))
        })?;
    }

    rig.palette("Scroll to bottom")?;
    fixture::until("the last line is visible again", || {
        rig.has_color(window, [23, 70, 180], 600)
    })?;
    rig.expect_shell(initial.pid, "same shell after scrolling")?;

    Ok(())
}
