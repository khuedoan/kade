use super::Rig;
use crate::fixture;
use anyhow::{Result, ensure};
use image::{RgbImage, imageops};
use std::fs;

fn configure(rig: &Rig, sidebar: i32, workspace: &str) -> Result<()> {
    configure_workspace(rig, &format!("sidebar_width = {sidebar}, {workspace}"))
}

fn configure_workspace(rig: &Rig, workspace: &str) -> Result<()> {
    let dir = rig.path("config/kade");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("next.lua"),
        format!(
            r##"return {{
                terminal = {{ cell_width = 10, line_height = 20, padding_x = 28, padding_y = 30, cursor_style = "bar" }},
                workspace = {{ sidebar_open = true, compact = true, pane_headers = false,
                    reveal_toolbar_on_hover = false, {workspace} }},
                theme = {{ mode = "dark", dark = {{
                    background = "#143c50", canvas = "#143c50", chrome = "#000000", cursor = "#ffff00",
                    selection_background = "#ff0080"
                }} }}
            }}"##
        ),
    )?;

    fs::rename(dir.join("next.lua"), dir.join("config.lua"))?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_cursor_after_reattaching_to_an_alternate_screen() -> Result<()> {
    let rig = Rig::with_host()?;
    configure(&rig, 160, "")?;

    let ready = rig.path("alternate");
    let app = format!(
        r"printf '\033[2J\033[H\033[0 q\033[?1049h\033[2 q\033[H'; echo ready > {}; read first; printf '\033[?1049l\033[H'; read second",
        fixture::shell_path(&ready)
    );
    rig.cli(&["send", "--submit", "main", &app])?;
    fixture::nonempty(&ready, "the program entered the alternate screen")?;

    let (_app, window) = rig.open_host()?;
    let cursor = [255, 255, 0];
    fixture::until("the program selected a solid block", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(188, 40).0 == cursor && frame.get_pixel(193, 40).0 == cursor)
    })?;

    rig.display.keys(&["Return"])?;
    fixture::until("the primary screen kept the configured bar", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(188, 40).0 == cursor && frame.get_pixel(193, 40).0 == [20, 60, 80])
    })?;
    rig.display.keys(&["Return"])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_copy_on_select() -> Result<()> {
    let rig = Rig::try_new()?;
    configure(&rig, 160, "copy_on_select = true")?;
    let (_app, window) = rig.open(&[])?;
    let display = &rig.display;

    rig.cmd(r"printf '\033[2J\033[HANCHOR\r\n'; read line")?;
    fixture::until("the bar cursor is on the next line", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(188, 60).0 == [255, 255, 0]
            && frame.get_pixel(193, 60).0 == [20, 60, 80])
    })?;

    display.write_clipboard("seed")?;
    display.keys(&["alt+y", "k", "0", "v", "l", "l"])?;
    fixture::until("Copy Mode selects ANC", || {
        rig.has_color(window, [255, 0, 128], 300)
    })?;

    display.move_pointer(window, 80, 300)?;
    display.click()?;
    display.keys(&["l"])?;
    fixture::until(
        "the keyboard selection extends after the sidebar click",
        || {
            let frame = rig.pixels(window)?;
            ensure!(
                display.read_clipboard()? == "seed",
                "a sidebar click copied the keyboard selection"
            );
            Ok(frame.get_pixel(223, 30).0 == [255, 0, 128])
        },
    )?;

    display.keys(&["y"])?;
    display.expect_clipboard("ANCH")?;

    display.move_pointer(window, 193, 40)?;
    display.press()?;
    display.move_pointer(window, 243, 40)?;
    fixture::until("the pointer selects the last character", || {
        Ok(rig.pixels(window)?.get_pixel(243, 30).0 == [255, 0, 128])
    })?;
    ensure!(display.read_clipboard()? == "ANCH", "copied before release");

    display.release()?;
    display.expect_clipboard("ANCHOR")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_reveals_the_active_tab_only_when_selection_changes() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let display = &rig.display;
    display.resize(window, 1120, 380)?;
    let first = rig.shell_pid("first tab")?;

    let visible = || -> Result<bool> {
        let image = rig.pixels(window)?;

        Ok((50..image.height() - 50)
            .filter(|&y| image.get_pixel(16, y).0 == [0x39, 0x39, 0x39])
            .count()
            >= 12)
    };
    fixture::until("the first row is selected", visible)?;

    for count in 2..=9 {
        display.keys(&["alt+t"])?;
        rig.wait_for_tabs(count)?;
    }

    let last = rig.shell_pid("ninth tab")?;
    ensure!(last != first);
    fixture::until("the list follows the new tab", visible)?;
    rig.screenshot(Some(window), "sidebar-last.png")?;

    display.move_pointer(window, 115, 185)?;
    display.scroll_vertical(-240.)?;
    display.move_pointer(window, 540, 185)?;
    fixture::until("scroll away from the selection", || Ok(!visible()?))?;
    rig.expect_shell(last, "scrolling leaves input on the ninth tab")?;
    ensure!(!visible()?, "terminal output reset the sidebar scroll");

    for (key, shell) in [
        ("alt+9", last),
        ("alt+1", first),
        ("alt+9", last),
        ("alt+1", first),
    ] {
        display.keys(&[key])?;
        rig.expect_shell(shell, key)?;
        fixture::until("keyboard navigation reveals the tab", visible)?;
    }

    rig.screenshot(Some(window), "sidebar-first.png")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_narrow_focus_sidebar_leaves_room_to_dismiss() -> Result<()> {
    const PANE: &str = "Focus pane · Build";

    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    configure(&rig, 480, "")?;
    let (_app, window) = rig.open(&["--local"])?;
    let pid = rig.shell_pid("terminal before Focus Mode")?;
    rig.palette("Rename pane")?;
    rig.cmd("Build")?;

    let d = &rig.display;
    d.resize(window, 400, 640)?;

    d.keys(&["alt+s", "alt+z", "alt+s"])?;
    rig.accessible(&[PANE])?;
    rig.screenshot(Some(window), "focus-narrow-left.png")?;

    d.move_pointer(window, 372, 280)?;
    d.click()?;
    let closed = || rig.accessible(&["Show sidebar", "without", PANE]);
    closed()?;

    configure(&rig, 480, r#"sidebar_position = "right""#)?;
    d.keys(&["alt+s"])?;
    rig.accessible(&[PANE])?;
    fixture::until("the reloaded sidebar is on the right", || {
        let image = rig.pixels(window)?;
        Ok(image.get_pixel(372, 280).0 == [0, 0, 0] && image.get_pixel(28, 280).0 != [0, 0, 0])
    })?;
    rig.screenshot(Some(window), "focus-narrow-right.png")?;

    d.move_pointer(window, 28, 280)?;
    d.click()?;
    closed()?;

    d.keys(&["alt+z"])?;
    d.resize(window, 1120, 720)?;
    rig.accessible(&["Sidebar width", "range", "160", "480", "480", "8"])?;
    rig.expect_shell(pid, "after closing both pane lists")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_focus_sidebar_yields_to_find_and_copy_mode() -> Result<()> {
    const PANE: &str = "Focus pane · Build";
    const FIND: &str = "Close Find · Esc";

    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    configure(&rig, 480, r#"sidebar_position = "right""#)?;
    let (_app, window) = rig.open(&["--local"])?;
    let pid = rig.shell_pid("terminal before Find")?;
    rig.palette("Rename pane")?;
    rig.cmd("Build")?;

    let d = &rig.display;
    d.resize(window, 650, 520)?;
    d.keys(&["alt+z", "alt+s"])?;
    rig.accessible(&[PANE])?;

    d.keys(&["ctrl+shift+f"])?;
    rig.accessible(&[FIND, "without", PANE])?;
    d.keys(&["Escape", "alt+s"])?;
    rig.accessible(&[PANE, "without", FIND])?;

    d.keys(&["alt+y"])?;
    rig.accessible(&["Show sidebar", "without", PANE])?;
    d.type_text("/", 8)?;
    rig.accessible(&[FIND, "without", PANE])?;
    d.keys(&["Escape"])?;

    rig.accessible(&["Show sidebar", "press"])?;
    rig.accessible(&[PANE, "without", FIND])?;
    d.keys(&["Escape"])?;
    rig.accessible(&["Show sidebar", "without", PANE])?;
    rig.expect_shell(pid, "the pane list returns input to the terminal")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_accessible_sidebar_width_respects_the_window_and_lua() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    configure_workspace(&rig, "")?;
    let (_app, window) = rig.open(&["--local"])?;
    let pid = rig.shell_pid("accessible sidebar shell")?;

    let width = |width: &str, maximum: &str, cols| -> Result<()> {
        rig.accessible(&["Sidebar width", "range", "160", width, maximum, "8"])?;
        fixture::until("the original shell has the requested width", || {
            Ok(rig.pty_size(pid)?.columns == cols)
        })
    };
    let set = |value: &str| rig.accessible(&["Sidebar width", "set", value]);

    rig.display.resize(window, 1120, 720)?;
    width("240", "480", 82)?;
    set("640")?;
    width("480", "480", 58)?;
    fixture::until("a screen reader can save the sidebar width", || {
        rig.saved_view(|view| view.preferences.sidebar_width == Some(480))
    })?;

    rig.display.resize(window, 720, 720)?;
    width("240", "240", 42)?;
    set("320")?;
    rig.display.resize(window, 1120, 720)?;
    width("480", "480", 58)?;

    configure(&rig, 280, r#"sidebar_position = "right""#)?;
    width("280", "480", 78)?;
    set("120")?;
    width("160", "480", 90)?;

    configure_workspace(&rig, "")?;
    width("480", "480", 58)?;
    rig.expect_shell(pid, "the width changed without restarting the terminal")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_resizes_live_cancels_and_remembers_its_width() -> Result<()> {
    let rig = Rig::try_new()?;
    configure_workspace(&rig, "")?;
    let (mut app, window) = rig.open(&["--local"])?;
    let display = &rig.display;
    display.resize(window, 1120, 720)?;
    let pid = rig.shell_pid("sidebar resize shell")?;

    let grid = |window, cols, terminal_x: u32, sidebar_x: u32| -> Result<bool> {
        if rig.pty_size(pid)?.columns != cols {
            return Ok(false);
        }

        let frame = rig.pixels(window)?;
        let terminal = |x| frame.get_pixel(x, 250).0 == [20, 60, 80];
        Ok(frame.width() > terminal_x.max(sidebar_x)
            && terminal(terminal_x)
            && !terminal(sidebar_x))
    };

    fixture::until("default sidebar leaves 82 columns", || {
        grid(window, 82, 240, 239)
    })?;

    let rect = display.geometry(window)?;
    display.move_pointer_in(rect, 237, 220)?;
    display.press()?;
    display.move_pointer_in(rect, 337, 220)?;
    fixture::until("the PTY resizes while the button is down", || {
        grid(window, 72, 340, 339)
    })?;
    ensure!(rig.saved_view(|view| view.preferences.sidebar_width.is_none())?);
    rig.screenshot(Some(window), "sidebar-held.png")?;

    display.keys(&["Escape"])?;
    fixture::until("Escape restores the original PTY size", || {
        grid(window, 82, 240, 239)
    })?;
    display.release()?;

    display.move_pointer_in(rect, 237, 220)?;
    display.press()?;
    display.move_pointer_in(rect, 337, 220)?;
    display.release()?;
    fixture::until("the release commits the new sidebar width", || {
        Ok(grid(window, 72, 340, 339)?
            && rig.saved_view(|view| view.preferences.sidebar_width == Some(340))?)
    })?;

    display.resize(window, 720, 720)?;
    fixture::until("a small window reserves 480 pixels for terminals", || {
        grid(window, 42, 240, 239)
    })?;

    display.resize(window, 1120, 720)?;
    fixture::until("a wider window restores the preferred width", || {
        grid(window, 72, 340, 339)
    })?;

    app.stop()?;
    let (_app, window) = rig.open(&["--local"])?;
    display.resize(window, 1120, 720)?;
    ensure!(rig.shell_pid("same shell after restart")? == pid);
    fixture::until("restart keeps the sidebar width", || {
        grid(window, 72, 340, 339)
    })?;

    configure(&rig, 280, r#"sidebar_position = "right""#)?;
    fixture::until("Lua takes precedence over the saved width", || {
        grid(window, 78, 839, 840)
    })?;

    display.move_pointer(window, 843, 220)?;
    display.press()?;
    display.move_pointer(window, 743, 220)?;
    fixture::until("the right edge follows the pointer", || {
        grid(window, 68, 739, 740)
    })?;
    display.release()?;

    display.click()?;
    display.click()?;
    fixture::until("double click resets to the Lua width", || {
        grid(window, 78, 839, 840)
    })?;

    configure_workspace(&rig, "")?;
    fixture::until("removing the setting restores the saved width", || {
        grid(window, 72, 340, 339)
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_restores_a_hidden_zoomed_terminal_on_cancel() -> Result<()> {
    let rig = Rig::try_new()?;
    configure_workspace(&rig, "")?;
    let (_app, window) = rig.open(&["--local"])?;
    let d = &rig.display;
    d.resize(window, 1120, 720)?;
    let first = rig.shell_pid("first pane")?;

    rig.palette("Split pane right")?;
    let second = rig.shell_pid("second pane")?;
    ensure!(second != first);
    fixture::until("both panes share the row", || {
        Ok(rig.pty_size(first)?.columns < 42 && rig.pty_size(second)?.columns < 42)
    })?;

    let hidden = rig.pty_size(first)?;
    d.keys(&["alt+f"])?;
    fixture::until("the second pane is zoomed", || {
        Ok(rig.pty_size(second)?.columns == 82)
    })?;

    d.move_pointer(window, 237, 220)?;
    d.press()?;
    d.move_pointer(window, 337, 220)?;
    fixture::until("only the zoomed pane resizes", || {
        Ok(rig.pty_size(second)?.columns == 72 && rig.pty_size(first)? == hidden)
    })?;

    d.keys(&["alt+t"])?;
    d.release()?;
    ensure!(rig.shell_pid("new tab")? != second);
    fixture::until("the hidden zoomed pane has its original size", || {
        Ok(rig.pty_size(second)?.columns == 82 && rig.pty_size(first)? == hidden)
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_remembers_a_resize_on_a_later_host() -> Result<()> {
    let mut rig = Rig::try_new()?;
    rig.start_named_host(None, "Server")?;
    let (_publisher, ticket) = rig.publish(&[])?;

    configure_workspace(&rig, "")?;
    let (mut app, window) = rig.open(&["--local"])?;
    let d = &rig.display;
    d.resize(window, 1120, 720)?;
    let local = rig.shell_pid("initial local shell")?;

    d.move_pointer(window, 237, 220)?;
    d.press()?;
    d.move_pointer(window, 337, 220)?;
    d.release()?;
    fixture::until("the local sidebar width was saved", || {
        rig.saved_view(|view| view.preferences.sidebar_width == Some(340))
    })?;

    rig.palette("Add a machine")?;
    d.write_clipboard(ticket.trim())?;
    d.keys(&["ctrl+v", "Return"])?;
    fixture::until("the new host is attached", || {
        Ok(rig.viewers()?.values().any(|n| *n > 0))
    })?;

    let remote = rig.shell_pid("new host shell")?;
    ensure!(remote != local);
    fixture::until("the same width applies to the new host", || {
        Ok(rig.pty_size(remote)?.columns == 72)
    })?;

    app.stop()?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    d.resize(window, 1120, 720)?;
    rig.expect_shell(remote, "reopened the remote shell alone")?;
    fixture::until("the new host remembers the width on its own", || {
        Ok(rig.pty_size(remote)?.columns == 72)
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_narrow_sidebar() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    configure(&rig, 160, "")?;
    let (_app, window) = rig.open(&[])?;
    let display = &rig.display;
    display.resize(window, 1000, 700)?;

    rig.cmd(r"printf '\033[2J\033[H\033[48;2;17;140;233m  \033[0m\r\n'")?;
    fixture::until("the first terminal cell has the configured padding", || {
        Ok(rig.pixels(window)?.get_pixel(188, 30).0 == [17, 140, 233])
    })?;

    let frame = rig.pixels(window)?;
    ensure!(
        frame.get_pixel(187, 30).0 == [20, 60, 80] && frame.get_pixel(188, 29).0 == [20, 60, 80]
    );
    ensure!(
        rig.shell("size", "$(stty size)", "custom terminal geometry")?
            .trim()
            == "32 78"
    );

    rig.screenshot(Some(window), "narrow-sidebar.png")?;
    ensure!(
        (72..88).all(|x| (13..31).all(|y| frame.get_pixel(x, y).0 == [0, 0, 0])),
        "toolbar actions overlap the sidebar toggle"
    );

    display.move_pointer(window, 56, 22)?;
    for x in [28, 188] {
        display.click()?;
        fixture::until("the same button toggles the sidebar", || {
            Ok(rig.pixels(window)?.get_pixel(x, 30).0 == [17, 140, 233])
        })?;
    }

    display.move_pointer(window, 104, 22)?;
    display.click()?;
    rig.accessible(&["Command palette", "press"])?;
    fixture::until("open the command palette from the narrow sidebar", || {
        rig.picker_has_selection(window, 70)
    })?;
    display.keys(&["Escape"])?;

    display.move_pointer(window, 136, 22)?;
    display.click()?;
    fixture::until("open a new tab from the narrow sidebar", || {
        Ok(rig.local_panes()?.len() == 2)
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_status_line_fills_the_partial_cell_before_padding() -> Result<()> {
    let rig = Rig::try_new()?;
    configure(&rig, 160, "")?;
    let (_app, window) = rig.open(&[])?;
    let display = &rig.display;
    display.resize(window, 1000, 700)?;
    let shell = rig.shell_pid("editor shell")?;

    rig.cmd(concat!(
        r"printf '\033[?1049h\033[2J\033[H\033[48;2;17;140;233m\033[2K",
        r"\033[1;12H\033[1mSTATUS\033[2;78H \033[3;1H\033[2K",
        r"\033[3;42H\033[0m \033[4;1H'; read line"
    ))?;

    let bar = [17, 140, 233];
    let canvas = [20, 60, 80];
    fixture::until("the status line and both partial rows are visible", || {
        let frame = rig.pixels(window)?;
        Ok(frame.width() == 1000
            && [40, 60, 80]
                .iter()
                .all(|&y| frame.get_pixel(967, y).0 == bar))
    })?;

    let frame = rig.pixels(window)?;
    for x in 968..972 {
        ensure!(
            frame.get_pixel(x, 40).0 == bar,
            "gap at x={x} after the status line"
        );
        ensure!(frame.get_pixel(x, 60).0 == canvas, "extended the last cell");
        ensure!(
            frame.get_pixel(x, 80).0 == canvas,
            "extended a row with a gap"
        );
    }

    ensure!(
        frame.get_pixel(972, 40).0 == canvas,
        "filled the right padding"
    );

    for (width, cols) in [(1050, 83), (1020, 80)] {
        display.resize(window, width, 700)?;
        fixture::until("the old band meets the padding at the new width", || {
            let frame = rig.pixels(window)?;
            let edge = width - 28;
            Ok(rig.pty_size(shell)?.columns == cols
                && frame.width() == width
                && (968..edge).all(|x| frame.get_pixel(x, 40).0 == bar)
                && frame.get_pixel(edge, 40).0 == canvas
                && frame.get_pixel(968, 60).0 == canvas
                && frame.get_pixel(968, 80).0 == canvas)
        })?;
    }

    display.resize(window, 1000, 700)?;
    fixture::until("the original grid and right padding are visible", || {
        let frame = rig.pixels(window)?;
        Ok(rig.pty_size(shell)?.columns == 78
            && frame.width() == 1000
            && frame.get_pixel(971, 40).0 == bar
            && frame.get_pixel(972, 40).0 == canvas)
    })?;

    display.move_pointer(window, 300, 40)?;
    display.press()?;
    display.move_pointer(window, 965, 40)?;
    fixture::until("the selection stops at the last cell", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(967, 40).0 == [255, 0, 128] && frame.get_pixel(968, 40).0 == bar)
    })?;
    display.release()
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_wide_sidebar_keeps_both_panes_visible() -> Result<()> {
    let rig = Rig::try_new()?;
    configure(&rig, 480, "dim_unfocused = false")?;
    let (_app, window) = rig.open(&[])?;
    rig.display.resize(window, 1080, 700)?;

    let first = rig.shell_pid("first terminal")?;
    rig.cmd(r"printf '\033[2J\033[H\033[48;2;17;140;233m        \033[0m\r\n'")?;
    rig.display.keys(&["alt+Return"])?;
    ensure!(rig.shell_pid("second terminal")? != first);
    rig.cmd(r"printf '\033[2J\033[H\033[48;2;220;110;33m        \033[0m\r\n'")?;

    for width in [900, 1080] {
        rig.display.resize(window, width, 700)?;
        fixture::until(
            "the second marker stays below the first after resize",
            || {
                let frame = rig.pixels(window)?;
                let middle = frame.height() as usize / 2;
                let mut top = frame.rows().take(middle).flatten();
                let mut bottom = frame.rows().skip(middle).flatten();
                Ok(frame.width() == width
                    && top.any(|p| p.0 == [17, 140, 233])
                    && bottom.any(|p| p.0 == [220, 110, 33]))
            },
        )?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pane_borders_after_zoom() -> Result<()> {
    let rig = Rig::try_new()?;
    rig.write_config(
        r##"return {
            workspace = { compact = false, pane_headers = false, dim_unfocused = false, pane_focus_highlight = true },
            theme = { mode = "dark", dark = { focus = "#e32a9c" } }
        }"##,
    )?;

    let (_app, window) = rig.open(&[])?;
    rig.display.resize(window, 1113, 713)?;

    let mark = |name: &str, [r, g, b]: [u8; 3]| -> Result<()> {
        rig.shell_pid(name)?;
        rig.cmd(&format!(
            r"printf '\033[?25l\033[2J\033[H\033[48;2;{r};{g};{b}m    \033[0m'; read -r line"
        ))?;
        fixture::until("color marker in the pane", || {
            rig.has_color(window, [r, g, b], 100)
        })
    };

    let left = [170, 34, 17];
    let right = [44, 153, 68];
    mark("left", left)?;
    rig.palette("Split pane right")?;
    mark("right", right)?;
    fixture::until("the focused pane has a border", || {
        rig.has_color(window, [227, 42, 156], 500)
    })?;
    let panes = || -> Result<RgbImage> {
        let frame = rig.pixels(window)?;
        let sidebar = 240;
        let (width, height) = (frame.width() - sidebar, frame.height());
        Ok(imageops::crop_imm(&frame, sidebar, 0, width, height).to_image())
    };
    let before = panes()?;
    rig.screenshot(Some(window), "pane-borders.png")?;
    ensure!(before.pixels().any(|p| p.0 == left));

    rig.display.keys(&["alt+f"])?;
    fixture::until("zoom shows only the right pane", || {
        let frame = rig.pixels(window)?;
        Ok(frame.pixels().any(|p| p.0 == right) && !frame.pixels().any(|p| p.0 == left))
    })?;

    rig.display.keys(&["alt+f"])?;
    fixture::until("zoom restores every pane pixel", || Ok(panes()? == before))
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_inactive_pane() -> Result<()> {
    let rig = Rig::try_new()?;
    let opacity = |content, background| {
        configure(
            &rig,
            160,
            &format!(
                "focus_follows_mouse = true, dim_unfocused = true, inactive_content_opacity = {content}, inactive_background_opacity = {background}"
            ),
        )
    };

    opacity(1, 0.)?;
    let (_app, window) = rig.open(&[])?;
    let first = rig.shell_pid("first terminal")?;
    rig.cmd(r"printf '\033[2J\033[H\033[38;2;20;60;80mSECRET\033[0;38;2;230;80;40;48;2;230;80;40mabcd\033[0;38;2;250;200;40mVISIBLE\033[0m\r\n'")?;
    fixture::until("colored text and background appear", || {
        rig.has_color(window, [230, 80, 40], 700)
    })?;

    rig.palette("Split pane right")?;
    fixture::until("the first pane has a transparent background", || {
        Ok(rig.pixels(window)?.get_pixel(200, 90).0 == [0, 0, 0])
    })?;
    let second = rig.shell_pid("second terminal")?;
    ensure!(first != second);

    let frame = rig.pixels(window)?;
    rig.screenshot(Some(window), "inactive-pane.png")?;
    ensure!(
        (188..248).all(|x| (30..50).all(|y| frame.get_pixel(x, y).0 == [0, 0, 0])),
        "blending the background revealed hidden text"
    );
    ensure!(frame.get_pixel(268, 40).0 == [230, 80, 40]);
    ensure!(frame.pixels().any(|pixel| pixel.0 == [250, 200, 40]));

    opacity(1, 0.5)?;
    fixture::until("only the background changes at half opacity", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(200, 90).0 == [10, 30, 40]
            && frame.get_pixel(268, 40).0 == [230, 80, 40])
    })?;

    opacity(0, 0.5)?;
    fixture::until("opacity hides only the inactive pane content", || {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(268, 40).0 == [10, 30, 40]
            && !frame.pixels().any(|pixel| pixel.0 == [250, 200, 40]))
    })?;

    rig.expect_line("é", || {
        rig.display.keys_with_delay(&["dead_acute"], 80)?;
        rig.display.move_pointer(window, 300, 300)?;
        rig.display.keys(&["e", "Return"])
    })?;

    rig.display.move_pointer(window, 800, 300)?;
    rig.display.move_pointer(window, 300, 300)?;
    fixture::until("hover restores the first pane content", || {
        rig.has_color(window, [230, 80, 40], 700)
    })?;
    rig.expect_shell(first, "input after hover")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_composition_ends_with_the_original_pane() -> Result<()> {
    let rig = Rig::with_host()?;
    configure(&rig, 160, "dim_unfocused = false")?;
    let (_app, window) = rig.open_host()?;

    let output = rig.path("text");
    rig.cmd(&format!(
        r#"printf '\033[2J\033[H\033[48;2;12;207;123m\033[K\033[0m\n'; IFS= read -r line; printf '%s' "$line" > {}"#,
        fixture::shell_path(&output)
    ))?;

    let full_width = || -> Result<bool> {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(frame.width() - 100, 40).0 == [12, 207, 123])
    };
    fixture::until("the first pane is ready", full_width)?;

    rig.palette("Split pane right")?;
    let other = rig.pane_shell("second pane is ready")?;
    fixture::until("the split is visible", || Ok(!full_width()?))?;

    rig.display.keys_with_delay(&["dead_acute"], 80)?;
    rig.cli(&["send", "--submit", &other.terminal, "exit"])?;
    fixture::until("the original pane has focus", full_width)?;

    rig.display.keys(&["e", "Return"])?;
    let text = fixture::nonempty(&output, "input after the other pane exited")?;
    ensure!(
        text == "e",
        "Composition reached a different shell. Got {text:?}"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_focus_history_skips_closed_shells_and_discards_forward_entries() -> Result<()> {
    let rig = Rig::try_new()?;
    configure(&rig, 240, "focus_previous_on_exit = true")?;
    let (_app, _window) = rig.open(&[])?;
    let pid = || rig.shell_pid("PID of the shell that received the command");
    let d = &rig.display;

    let first = pid()?;
    d.keys(&["alt+t"])?;
    let second = pid()?;
    d.keys(&["alt+t"])?;
    let third = pid()?;
    ensure!(first != second && second != third && first != third);
    rig.wait_for_tabs(3)?;

    d.keys(&["alt+1"])?;
    ensure!(pid()? == first);
    d.keys(&["alt+3"])?;
    ensure!(pid()? == third);

    rig.cmd("exit")?;
    rig.wait_for_tabs(2)?;
    ensure!(pid()? == first, "exit selected the adjacent tab");

    d.keys(&["alt+u"])?;
    ensure!(pid()? == second, "back did not skip the closed shell");
    d.keys(&["alt+i"])?;
    ensure!(pid()? == first, "forward did not restore the live shell");

    d.keys(&["alt+u", "alt+t"])?;
    let next = pid()?;
    ensure!(next != first && next != second);
    d.keys(&["alt+i"])?;
    ensure!(pid()? == next, "a new tab kept a stale forward entry");

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_quick_terminal_returns_to_the_same_process() -> Result<()> {
    let rig = Rig::try_new()?;
    let config = rig.path("config/kade");
    fs::create_dir_all(&config)?;
    let work = rig.path("work files");
    fs::create_dir(&work)?;
    fs::write(
        config.join("config.lua"),
        format!(
            r#"return {{
        terminal = {{
            initial_directory = "{}",
            startup_command = {{"sh", "-c", "export KADE_PROBE=ready; exec sh"}},
        }},
        shortcuts = {{ bindings = {{ ["ctrl+alt+j"] = "terminal.toggle_quick" }} }},
    }}"#,
            work.display()
        ),
    )?;

    let (_app, _window) = rig.open(&[])?;
    let identity = || {
        rig.shell(
            "identity",
            "$$ $KADE_PROBE \"$PWD\"",
            "local shell identity",
        )
    };

    let original = identity()?;
    ensure!(
        original
            .trim_end()
            .ends_with(&format!(" ready {}", work.display()))
    );

    rig.display.keys(&["ctrl+alt+j"])?;
    let scratch = identity()?;
    ensure!(
        original != scratch
            && scratch
                .trim_end()
                .ends_with(&format!(" ready {}", work.display()))
    );

    rig.palette("Toggle quick terminal")?;
    ensure!(identity()? == original);
    rig.display.keys(&["ctrl+alt+j"])?;
    ensure!(identity()? == scratch);

    rig.wait_for_tabs(2)?;
    rig.display.keys(&["ctrl+alt+j"])?;
    ensure!(identity()? == original);

    rig.cmd("exit")?;
    rig.wait_for_tabs(1)?;
    ensure!(identity()? == scratch);
    rig.display.keys(&["ctrl+alt+j"])?;
    ensure!(identity()? == scratch);

    rig.display.keys(&["ctrl+alt+j"])?;
    rig.wait_for_tabs(2)?;
    let replacement = identity()?;
    ensure!(replacement != original && replacement != scratch);
    rig.display.keys(&["ctrl+alt+j"])?;
    ensure!(identity()? == scratch);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_early_failure_keeps_the_error_until_enter() -> Result<()> {
    fn dismiss(rig: &Rig) -> Result<()> {
        fixture::until("command error and exit code are visible", || {
            rig.display.keys(&["ctrl+shift+a", "ctrl+shift+c"])?;
            Ok(rig.display.read_clipboard().is_ok_and(|screen| {
                screen.contains("build failed")
                    && screen.contains("status 17. Press Enter to close.")
            }))
        })?;

        rig.display.keys(&["Escape", "Return"])
    }

    let rig = Rig::with_host()?;
    let (app, _) = rig.open_host()?;
    let original = rig.shell_pid("original shell")?;

    rig.cli(&[
        "window",
        "new",
        "--focus",
        "--",
        "sh",
        "-c",
        "echo build failed >&2; exit 17",
    ])?;

    dismiss(&rig)?;
    fixture::until("the failed tab closes", || Ok(rig.viewers()?.len() == 1))?;
    rig.expect_shell(original, "focus returns to the original shell")?;
    drop(app);

    let rig = Rig::try_new()?;
    let config = rig.path("config/kade");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.lua"),
        r#"return {
        terminal = {startup_command = {"sh", "-c", "echo build failed >&2; exit 17"}},
        workspace = {last_tab_action = "close"},
    }"#,
    )?;

    let (mut app, _) = rig.open(&[])?;
    dismiss(&rig)?;
    app.exited_cleanly()
}
