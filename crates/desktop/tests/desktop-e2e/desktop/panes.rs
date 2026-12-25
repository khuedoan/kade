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

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_zoom_after_the_last_shell_exits_keeps_the_window_usable() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.display.resize(window, 1120, 720)?;
    let first = rig.shell_pid("initial shell")?;

    rig.cmd("exit")?;
    fixture::until("the last local shell is gone", || {
        Ok(rig.local_panes()?.is_empty())
    })?;

    rig.display.keys(&["alt+f", "alt+equal", "alt+-"])?;
    rig.palette("New terminal")?;
    ensure!(rig.shell_pid("new shell in the empty tab")? != first);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_float_edge_gestures_and_header_zoom() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let d = &rig.display;
    d.resize(window, 1100, 720)?;
    rig.shell_pid("initial shell")?;

    rig.palette("Split pane right")?;
    let split = rig.fitted_shell("split")?;

    rig.palette("Float or dock pane")?;
    let rect = d.geometry(window)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let width = rect.width - sidebar;
    let left = sidebar + width / 5;
    let top = rect.height / 7;
    let right = left + width * 3 / 5;
    let edge =
        |x, y| -> Result<bool> { Ok(rig.pixels(window)?.get_pixel(x, y).0 == super::FLOAT_EDGE) };
    fixture::until("the original floating edge", || edge(left, top + 80))?;
    let float = rig.resized_shell("floating", Some(split.size))?;

    d.move_pointer_in(rect, right - 2, top + 90)?;
    d.press()?;
    d.move_pointer_in(rect, right - 2, top + 127)?;
    fixture::until("motion along the edge moves the pane", || {
        edge(left + 95, top + 37)
    })?;

    d.move_pointer_in(rect, right + 38, top + 127)?;
    fixture::until("the same gesture remains a move", || {
        edge(left + 40, top + 90)
    })?;
    d.release()?;
    let moved = rig.shell_geometry("moved")?;
    ensure!(moved.size == float.size && moved.pid == float.pid);

    d.move_pointer_in(rect, right + 38, top + 127)?;
    d.press()?;
    d.move_pointer_in(rect, right + 88, top + 127)?;
    fixture::until("motion across an edge resizes the pane", || {
        edge(right + 89, top + 115)
    })?;
    let held = fixture::wait("the floating PTY resizes before release", WAIT, || {
        let size = rig.pty_size(moved.pid)?;
        Ok((size.columns > moved.size.columns && size.rows == moved.size.rows).then_some(size))
    })?;

    d.keys(&["Escape"])?;
    d.release()?;
    fixture::until("cancel restores the floating PTY without input", || {
        Ok(rig.pty_size(moved.pid)? == moved.size && edge(right + 39, top + 115)?)
    })?;

    d.move_pointer_in(rect, right + 38, top + 127)?;
    d.press()?;
    d.move_pointer_in(rect, right + 88, top + 127)?;
    d.release()?;
    fixture::until("release keeps the floating preview size", || {
        Ok(rig.pty_size(moved.pid)? == held)
    })?;
    let resized = rig.resized_shell("resized", Some(moved.size))?;
    ensure!(resized.size == held);

    d.move_pointer_in(rect, left + 250, top + 53)?;
    d.click()?;
    d.click()?;
    let large = rig.resized_shell("zoomed", Some(resized.size))?;
    ensure!(large.pid == resized.pid && large.size.rows > resized.size.rows);
    rig.screenshot(Some(window), "float-zoom.png")?;

    d.move_pointer_in(rect, sidebar + 200, 24)?;
    d.click()?;
    d.click()?;
    fixture::until("the floating pane returns to its previous bounds", || {
        edge(right + 89, top + 115)
    })?;
    let restored = rig.resized_shell("restored", Some(large.size))?;
    ensure!(restored.pid == resized.pid && restored.size == resized.size);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_editor_colors_the_whole_floating_pane() -> Result<()> {
    let rig = Rig::try_new()?;
    rig.write_config("return { terminal = { line_height = 14 } }")?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.display.resize(window, 1100, 720)?;
    rig.shell_pid("first shell")?;

    rig.palette("Split pane right")?;
    let split = rig.fitted_shell("second")?;

    rig.palette("Float or dock pane")?;
    let rect = rig.display.geometry(window)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let width = rect.width - sidebar;
    let left = sidebar + width / 5;
    let top = rect.height / 7;
    let right = left + width * 3 / 5;
    let bottom = top + rect.height * 2 / 3;
    let center = u32::midpoint(left, right);

    fixture::until("a neutral frame surrounds the floating shell", || {
        Ok(rig.pixels(window)?.get_pixel(center, top).0 == super::FLOAT_EDGE)
    })?;
    let floating = rig.resized_shell("floating", Some(split.size))?;
    ensure!(
        floating.size.rows == 31,
        "A 480-pixel floating pane should fit 31 lines of 14 pixels, got {}",
        floating.size.rows
    );

    rig.cmd(r"printf '\033[?1049h\033[48;2;20;21;27m\033[2J\033[H'; read -r line; printf '\033[0m\033[?1049l'")?;
    let editor = [20, 21, 27];
    fixture::until("the editor fills the floating pane", || {
        Ok(rig.pixels(window)?.get_pixel(center, top + 75).0 == editor)
    })?;
    rig.screenshot(Some(window), "floating-editor.png")?;

    let pixels = rig.pixels(window)?;
    ensure!(
        pixels.get_pixel(center, top + 4).0 == editor
            && (top + 65..bottom - 2).all(|y| pixels.get_pixel(center, y).0 == editor)
            && (left + 2..right - 2).all(|x| pixels.get_pixel(x, top + 75).0 == editor),
        "The editor background must extend through partial cells and padding to the frame"
    );

    rig.display.move_pointer_in(rect, right - 2, top + 90)?;
    rig.display.press()?;
    rig.display.move_pointer_in(rect, right + 48, top + 90)?;
    let wider = fixture::wait("the editor fills the wider floating frame", WAIT, || {
        let size = rig.pty_size(floating.pid)?;
        let image = rig.pixels(window)?;
        Ok((size.columns > floating.size.columns
            && image.get_pixel(right + 49, top + 75).0 == super::FLOAT_EDGE
            && image.get_pixel(center, top + 4).0 == editor
            && (left + 2..right + 48).all(|x| image.get_pixel(x, top + 75).0 == editor))
        .then_some(size))
    })?;
    rig.screenshot(Some(window), "floating-editor-drag.png")?;
    rig.display.release()?;

    rig.display.keys(&["Return"])?;
    fixture::until("the floating header returns to the shell color", || {
        Ok(rig.pixels(window)?.get_pixel(center, top + 4).0 == [0x17, 0x17, 0x17])
    })?;

    rig.write_config("return { terminal = { line_height = 14, padding_y = 20 } }")?;
    let padded = rig.resized_shell("padded", Some(wider))?;
    ensure!(
        padded.size.rows == 29,
        "Custom padding must apply above and below the terminal"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_reopened_split_receives_resize_without_focus() -> Result<()> {
    let rig = Rig::with_host()?;
    let (mut app, window) = rig.open_host()?;
    rig.shell_pid("initial hosted shell")?;
    rig.display.resize(window, 1140, 700)?;

    rig.display.keys(&["alt+t"])?;
    let left = rig.pane_shell("new hosted tab")?;
    rig.palette("Split pane right")?;
    let right = rig.shell_geometry("right")?;
    app.stop()?;

    let script = rig.path("watch-size.py");
    let rows = rig.path("rows");
    fs::write(
        &script,
        r"import os, signal, sys
def resized(*_):
    with open(sys.argv[1], 'w') as out:
        print(os.get_terminal_size().lines, file=out)
signal.signal(signal.SIGWINCH, resized)
resized()
while True:
    signal.pause()
",
    )?;

    let run = format!(
        "python3 {} {}",
        fixture::shell_path(&script),
        fixture::shell_path(&rows)
    );
    rig.cli(&["send", "--submit", &left.terminal, &run])?;
    fixture::nonempty(&rows, "unfocused program starts")?;

    let (_app, window) = rig.open_host()?;
    let restored = rig.shell_geometry("restored")?;
    ensure!(restored.pid == right.pid);
    fixture::until("the restored split has matching rows", || {
        Ok(fs::read_to_string(&rows)?.trim() == restored.size.rows.to_string())
    })?;

    rig.display.resize(window, 1140, 860)?;
    let resized = fixture::wait("the focused terminal changes height", WAIT, || {
        let after = rig.shell_geometry("resized")?;
        ensure!(after.pid == right.pid);
        Ok((after.size.rows != restored.size.rows).then_some(after.size.rows))
    })?;

    fixture::until("SIGWINCH also reaches the unfocused split", || {
        Ok(fs::read_to_string(&rows)?.trim() == resized.to_string())
    })?;

    let control: PaneControlStatus =
        serde_json::from_str(&rig.cli(&["block", "control", &left.terminal, "status"])?)?;
    ensure!(control.controller.is_none(), "Resizing took input control");

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_resizing_a_clipped_float_keeps_its_visible_origin() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    rig.display.resize(window, 1100, 700)?;
    rig.shell_pid("first shell")?;

    rig.display.keys(&["alt+t"])?;
    rig.shell_pid("tab")?;
    rig.palette("Split pane right")?;
    let pid = rig.shell_pid("second shell")?;
    rig.palette("Float or dock pane")?;

    let saved = || -> Result<_> {
        Ok(rig
            .host_tabs()?
            .iter()
            .find_map(|entry| entry.layout.floating.first().map(|group| group.bounds)))
    };
    fixture::until("the host saves the initial floating pane", || {
        Ok(saved()?.is_some())
    })?;
    let initial = saved()?.context("Missing floating pane")?;

    rig.display.resize(window, 880, 480)?;
    let rect = rig.display.geometry(window)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let left = rect.width - u32::from(initial.width);
    let y = u32::from(initial.y) + 90;
    ensure!(left < sidebar + u32::from(initial.x));
    ensure!(rect.height < u32::from(initial.y) + u32::from(initial.height));
    let anchored =
        || -> Result<_> { Ok(rig.pixels(window)?.get_pixel(left, y).0 == super::FLOAT_EDGE) };
    fixture::until("the smaller window clips the floating position", anchored)?;

    rig.display.move_pointer_in(rect, rect.width - 7, y)?;
    rig.display.press()?;
    rig.display.move_pointer_in(rect, rect.width - 97, y)?;
    rig.display.release()?;
    fixture::until("the host receives the narrower width", || {
        Ok(saved()?.is_some_and(|b| b.width == initial.width - 90))
    })?;

    let resized = saved()?.context("Missing resized pane")?;
    ensure!(
        sidebar + u32::from(resized.x) == left,
        "Saved {resized:?}, expected left edge {left}"
    );
    rig.expect_shell(pid, "same running shell")?;
    ensure!(anchored()?, "The host reply moved the left edge");
    ensure!(
        (resized.y, resized.height) == (initial.y, initial.height),
        "A horizontal resize changed the saved vertical bounds from {initial:?} to {resized:?}"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pane_movement_local() -> Result<()> {
    super::pane_drop::move_between_tabs(false)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pane_movement_hosted() -> Result<()> {
    super::pane_drop::move_between_tabs(true)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_tab_overview() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let display = &rig.display;
    display.resize(window, 1100, 700)?;
    rig.shell_pid("the initial terminal accepts input")?;

    display.move_pointer(window, display.geometry(window)?.width - 35, 25)?;
    display.click()?;
    rig.cmd("Split right")?;
    let split = rig.shell_pid("the new split accepts input")?;

    display.keys(&["alt+h"])?;
    rig.cmd(r"printf '\033[48;2;150;42;21m\033[2J'")?;
    display.keys(&["alt+l"])?;
    let signal = rig.path("repaint");

    rig.cmd(&format!(
        r"until test -f {}; do sleep 0.05; done; printf '\033[?2026h\033[48;2;20;145;82m\033[2J'",
        fixture::shell_path(&signal)
    ))?;

    display.keys(&["alt+t"])?;
    let second = rig.shell_pid("the second tab accepts input")?;
    let resize = rig.path("resize");
    rig.cmd(&format!(
        "trap \"touch {}\" WINCH",
        fixture::shell_path(&resize)
    ))?;

    display.keys(&["alt+g", "Left"])?;
    fixture::until("the first tab shows its left split", || {
        Ok(rig.pixels(window)?.get_pixel(125, 180).0 == [150, 42, 21])
    })?;

    fs::write(signal, "")?;
    fixture::until("the redraw timeout in the idle overview", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(125, 180).0 == [150, 42, 21]
            && frame.get_pixel(390, 180).0 == [20, 145, 82])
    })?;
    rig.screenshot(Some(window), "tab-overview.png")?;

    display.keys(&["x", "Escape"])?;
    rig.expect_shell(second, "Escape keeps the current shell")?;
    ensure!(!resize.exists(), "The overview resized the shell");

    rig.palette("peek")?;
    display.keys(&["Left", "Return"])?;
    rig.expect_shell(split, "Enter restores the last focused split")?;

    display.keys(&["alt+g"])?;
    fixture::until("the overview opens again", || {
        Ok(rig.pixels(window)?.get_pixel(125, 180).0 == [150, 42, 21])
    })?;
    display.move_pointer(window, 820, 175)?;
    display.click()?;
    rig.expect_shell(second, "clicking opens the second tab")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_compact_pane_drag() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    rig.display.resize(window, 630, 630)?;
    let source = rig.shell_pid("the source shell accepts input")?;

    rig.display.keys(&["alt+t"])?;
    let target = rig.shell_pid("the target shell accepts input")?;
    ensure!(source != target);
    rig.display.keys(&["alt+1"])?;

    rig.display.move_pointer(window, 289, 606)?;
    rig.display.press()?;
    rig.display.move_pointer(window, 300, 595)?;
    thread::sleep(Duration::from_millis(60));
    rig.display.move_pointer(window, 51, 28)?;
    rig.display.move_pointer(window, 52, 28)?;

    let has_picker_color = |x, y, color| {
        let pixels = rig.pixels(window)?;
        Ok(pixels.get_pixel(x, y).0 == color)
    };
    fixture::until(
        "the compact tab selector opens the picker during the drag",
        || has_picker_color(470, 70, [0x26, 0x26, 0x26]),
    )?;

    rig.display.move_pointer(window, 160, 163)?;
    fixture::until("the compact tab picker highlights the destination", || {
        has_picker_color(400, 163, [0x39, 0x39, 0x39])
    })?;
    rig.screenshot(Some(window), "compact-pane-drop.png")?;

    rig.display.release()?;
    let moved = rig.shell_pid("the moved pane accepts input")?;
    ensure!(moved == source);

    rig.palette("Next pane")?;
    let previous = rig.shell_pid("the destination still has its original pane")?;
    ensure!(previous == target);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_follows_cli_detach_and_place_without_restarting_the_shell() -> Result<()> {
    let mut rig = Rig::try_new()?;
    rig.start_host(None)?;
    let (_app, _window) = rig.open_host()?;
    rig.shell_pid("initial terminal")?;
    rig.display.keys(&["alt+t"])?;
    let left = rig.pane_shell("first member of the tab")?;
    rig.palette("Split pane best fit")?;
    let right = rig.pane_shell("second member of the tab")?;
    let tab = rig
        .host_tabs()?
        .into_iter()
        .find(|entry| entry.layout.blocks.contains(&right.block))
        .context("Missing the split tab")?;
    let catalog: Catalog = serde_json::from_str(&rig.cli(&["api", "catalog"])?)?;
    let process = catalog
        .process(&right.terminal)
        .context("Missing the split process")?;
    let block = process.block.to_string();

    rig.cli(&["block", "detach", &block, &tab.id.to_string()])?;
    fixture::until("the desktop leaves the detached terminal", || {
        Ok(rig.viewers()?.get(&right.pid) == Some(&0)
            && rig.saved_view(|view| !view.contains(&right.terminal))?)
    })?;
    rig.expect_shell(left.pid, "the remaining split receives input")?;

    rig.cli(&["block", "place", &block, &tab.id.to_string(), "right"])?;
    fixture::until("the original process returns in the same tab", || {
        rig.saved_view(|view| view.process(&right.terminal) == Some(process))
    })?;
    rig.palette("Next pane")?;
    assert_eq!(rig.pane_shell("the placed pane receives input")?, right);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_detach_running_split() -> Result<()> {
    for hosted in [false, true] {
        let mut rig = Rig::try_new()?;
        let (_app, window) = if hosted {
            rig.start_host(None)?;
            rig.open_host()?
        } else {
            rig.open(&[])?
        };

        let main = rig.shell_pid("initial tab")?;
        rig.display.keys(&["alt+t"])?;
        let source = rig.pane_shell("source pane")?;

        rig.palette("Split pane best fit")?;
        let split = rig.pane_shell("split pane")?;
        assert_ne!(source.pid, split.pid);

        rig.palette("Move pane to new tab")?;
        fixture::wait("the split has its own selected tab", WAIT, || {
            rig.sidebar_tabs::<3>(window, 2)
        })?;
        assert_eq!(rig.pane_shell("detached split keeps focus")?, split);

        if hosted {
            let tabs = rig.host_tabs()?;
            for block in [source.block, split.block] {
                assert_eq!(
                    tabs.iter().filter(|t| t.layout.blocks == [block]).count(),
                    1
                );
            }
        }

        rig.display.keys(&["alt+2"])?;
        assert_eq!(rig.pane_shell("source still accepts input")?, source);
        rig.palette("Close tabs to the right")?;
        fixture::wait("only the detached tab closes", WAIT, || {
            rig.sidebar_tabs::<2>(window, 1)
        })?;

        rig.display.keys(&["alt+1"])?;
        rig.expect_shell(main, "initial tab was not closed")?;
    }

    Ok(())
}
