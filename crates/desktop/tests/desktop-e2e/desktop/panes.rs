use super::{GridSize, Rig};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::terminal::PaneControlStatus;
use nix::unistd::Pid;
use std::time::Duration;
use std::{fs, thread};

impl Rig {
    pub(super) fn pty_size(&self, pid: Pid) -> Result<GridSize> {
        let tty = format!("/proc/{pid}/fd/0");
        let size = fixture::text(self.display.cmd("stty").args(["-F", &tty, "size"]))?;
        let (rows, columns) = size.trim().split_once(' ').context("Missing PTY width")?;

        Ok(GridSize {
            rows: rows.parse()?,
            columns: columns.parse()?,
        })
    }

    pub(super) fn divider_at(&self, window: u64, x: u32) -> Result<bool> {
        let pixels = self.pixels(window)?;
        let [_, r, g, b] = DARK.chrome.to_be_bytes();
        let gap = |x| pixels.get_pixel(x, 240).0 == [r, g, b];
        Ok(gap(x - 2) && gap(x + 2) && !gap(x - 5) && !gap(x + 5))
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_divider_snap_reset_and_cancel() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.wait_for_host(window, "This computer")?;
    let d = &rig.display;
    d.resize(window, 1120, 720)?;
    let first = rig.shell_pid("initial shell")?;

    rig.palette("Split pane right")?;
    let split = rig.fitted_shell("split")?;

    let cols = rig.path("cols");
    let script = rig.path("watch-cols.py");
    fs::write(
        &script,
        r"import os, signal
def resize(*_):
    print(os.get_terminal_size(0).columns)
signal.signal(signal.SIGWINCH, resize)
resize()
while True:
    signal.pause()
",
    )?;

    rig.cmd(&format!(
        "python3 -u {} > {}",
        fixture::shell_path(&script),
        fixture::shell_path(&cols)
    ))?;
    let initial = split.size.columns.to_string();
    ensure!(fixture::nonempty(&cols, "initial PTY width")?.trim() == initial);

    let rect = d.geometry(window)?;
    let mid = u32::midpoint(rect.width, kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32);
    let at = |x, centered| {
        let width = fs::read_to_string(&cols)?;
        Ok(rig.divider_at(window, x)?
            && width
                .lines()
                .last()
                .is_some_and(|last| (last == initial) == centered))
    };

    let moved = mid + 92;
    d.move_pointer_in(rect, mid, 240)?;
    d.press()?;
    d.move_pointer_in(rect, moved, 240)?;
    fixture::until("a held drag resizes the shell", || at(moved, false))?;

    d.right_click()?;
    d.keys(&["Escape"])?;
    fixture::until("Escape restores the layout and PTY width", || at(mid, true))?;
    d.release()?;

    d.move_pointer_in(rect, mid, 240)?;
    d.press()?;
    d.move_pointer_in(rect, moved, 240)?;
    d.release()?;
    fixture::until("the second drag sets the width", || at(moved, false))?;

    d.click()?;
    d.click()?;
    fixture::until("a double click centers the split", || at(mid, true))?;

    d.move_pointer_in(rect, mid, 240)?;
    d.press()?;
    d.move_pointer_in(rect, moved, 240)?;
    fixture::until("the divider can move again", || at(moved, false))?;

    d.move_pointer_in(rect, mid + 6, 240)?;
    fixture::until("the divider snaps before release", || at(mid, true))?;
    rig.screenshot(Some(window), "center-held.png")?;

    d.release()?;
    d.move_pointer_in(rect, moved, 240)?;
    fixture::until("release preserves the center and PTY width", || {
        at(mid, true)
    })?;
    rig.screenshot(Some(window), "center-released.png")?;

    d.move_pointer_in(rect, mid, 240)?;
    d.press()?;
    d.move_pointer_in(rect, moved, 240)?;
    fixture::until("a live resize before switching tabs", || at(moved, false))?;

    d.keys(&["alt+t"])?;
    d.release()?;
    let next = rig.shell_pid("the new tab is active")?;
    ensure!(next != split.pid);
    fixture::until("the hidden shell regains its original grid", || {
        Ok(rig.pty_size(split.pid)? == split.size)
    })?;

    d.keys(&["alt+1"])?;
    fixture::until("the saved divider position is unchanged", || at(mid, true))?;

    let original = rig.pty_size(first)?;
    d.move_pointer_in(rect, mid, 240)?;
    d.press()?;
    d.move_pointer_in(rect, moved, 240)?;
    fixture::until("both terminals follow the divider", || {
        Ok(at(moved, false)? && rig.pty_size(first)?.columns > original.columns)
    })?;

    d.resize(window, 620, 720)?;
    fixture::until("only the active pane uses the narrow window", || {
        Ok(rig.pty_size(split.pid)?.columns > split.size.columns
            && rig.pty_size(first)? == original)
    })?;
    d.release()?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_keyboard_resize_cancels_a_held_divider() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let d = &rig.display;
    d.resize(window, 1120, 720)?;
    let first = rig.shell_pid("initial shell")?;

    rig.palette("Split pane right")?;
    let right = rig.fitted_shell("right")?;

    let rect = d.geometry(window)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let mid = u32::midpoint(rect.width, sidebar);
    fixture::until("both panes have half the workspace", || {
        rig.divider_at(window, mid)
    })?;

    let left = rig.pty_size(first)?;
    d.move_pointer_in(rect, mid, 240)?;
    d.press()?;
    d.move_pointer_in(rect, mid + 92, 240)?;
    fixture::until("the pointer narrows the right pane", || {
        Ok(rig.pty_size(right.pid)?.columns < right.size.columns)
    })?;

    d.keys(&["alt+equal"])?;
    d.release()?;
    fixture::until("the keyboard resize survives mouse release", || {
        Ok(rig.pty_size(first)?.columns < left.columns
            && rig.pty_size(right.pid)?.columns > right.size.columns
            && rig.divider_at(window, sidebar + (rect.width - sidebar) * 45 / 100)?)
    })?;

    for (key, smallest, preview) in [
        ("alt+equal", first, "grow-right.png"),
        ("alt+-", right.pid, "shrink-right.png"),
    ] {
        d.keys(&[key; 20])?;
        ensure!(rig.shell_pid("same focused shell after repeated resize")? == right.pid);
        let cols = rig.pty_size(smallest)?.columns;
        rig.screenshot(Some(window), preview)?;
        ensure!(cols == 20, "{key} left {cols} columns in the smaller pane");
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_losing_focus_cancels_a_live_pane_resize() -> Result<()> {
    let rig = Rig::with_host()?;
    let d = &rig.display;
    let (_other, other) = rig.open_host()?;
    let (_app, window) = rig.open(&["--local"])?;
    d.resize(window, 1120, 720)?;
    let first = rig.shell_pid("initial shell")?;

    rig.palette("Split pane right")?;
    let split = rig.fitted_shell("right pane")?;

    let rect = d.geometry(window)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let middle = u32::midpoint(rect.width, sidebar);
    fixture::until("both panes are visible", || rig.divider_at(window, middle))?;

    let check = |edge, step, original| -> Result<()> {
        let left = rig.pty_size(first)?;
        d.move_pointer_in(rect, edge, 240)?;
        d.press()?;
        d.move_pointer_in(rect, step, 240)?;
        fixture::until("the PTY resizes during a drag", || {
            Ok(rig.pty_size(split.pid)? != original)
        })?;

        d.focus(other)?;
        fixture::until(
            "losing focus restores both PTYs before mouse release",
            || Ok(rig.pty_size(first)? == left && rig.pty_size(split.pid)? == original),
        )?;
        d.release()?;

        d.focus(window)?;
        rig.expect_shell(split.pid, "the original terminal has focus")?;
        ensure!(rig.pty_size(first)? == left && rig.pty_size(split.pid)? == original);

        Ok(())
    };

    check(middle, middle + 90, split.size)?;

    rig.palette("Float or dock pane")?;
    let float = rig.resized_shell("floating pane", Some(split.size))?;
    let edge = sidebar + (rect.width - sidebar) * 4 / 5 - 2;
    check(edge, edge + 60, float.size)
}
