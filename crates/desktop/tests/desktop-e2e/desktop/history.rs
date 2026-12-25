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
