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
