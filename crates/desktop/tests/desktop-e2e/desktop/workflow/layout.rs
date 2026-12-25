use super::{Hosted, Local};
use crate::desktop::{self, GridSize, Rig};
use crate::fixture::{self, WAIT};
use anyhow::{Result, ensure};
use nix::unistd::Pid;
use std::path::Path;
use std::thread;
use std::time::Duration;

pub(super) fn columns(rig: &Rig, shells: [Pid; 2]) -> Result<[u16; 2]> {
    Ok([
        rig.pty_size(shells[0])?.columns,
        rig.pty_size(shells[1])?.columns,
    ])
}

pub(super) fn delayed_split(rig: &Rig, window: u64, shells: [Pid; 2]) -> Result<(u32, [u16; 2])> {
    let d = &rig.display;
    let rect = d.geometry(window)?;
    let left = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let center = u32::midpoint(left, rect.width);

    let target = left + (rect.width - left) * 3 / 5 + 4;
    let initial = fixture::wait("both shells fit the equal split", WAIT, || {
        let [a, b] = columns(rig, shells)?;
        Ok((a.abs_diff(b) <= 1 && rig.divider_at(window, center)?).then_some([a, b]))
    })?;

    rig.cmd(&format!(
        r"printf '\033[2J\033[H%-{}s\033[48;2;12;207;123m  \033[0m\n' 'Remote terminal'",
        initial[1] - 4
    ))?;

    let marker = || -> Result<Option<(u32, u32)>> {
        Ok(rig
            .pixels(window)?
            .enumerate_pixels()
            .find_map(|(x, y, p)| (x > center && p.0 == [12, 207, 123]).then_some((x, y))))
    };
    let original = fixture::wait("the mark at the end of the wide row", WAIT, marker)?;
    ensure!(original.0 > u32::midpoint(target, rect.width));
    rig.screenshot(Some(window), "delayed-initial.png")?;

    d.move_pointer_in(rect, center, 240)?;
    d.press()?;
    d.move_pointer_in(rect, target, 240)?;
    let held = fixture::wait(
        "the drag reaches both remote PTYs before release",
        WAIT,
        || {
            let [a, b] = columns(rig, shells)?;
            Ok(
                (a > initial[0] && b < initial[1] && rig.divider_at(window, target)?)
                    .then_some([a, b]),
            )
        },
    )?;

    let wrapped = fixture::wait("the terminal reflows before release", WAIT, || {
        Ok(marker()?.filter(|&(x, y)| x < u32::midpoint(target, rect.width) && y > original.1))
    })?;
    rig.screenshot(Some(window), "delayed-held.png")?;

    d.keys(&["Escape"])?;
    d.release()?;
    fixture::until("Escape restores both remote PTYs", || {
        Ok(columns(rig, shells)? == initial
            && rig.divider_at(window, center)?
            && marker()? == Some(original))
    })?;
    rig.screenshot(Some(window), "delayed-cancel.png")?;

    d.move_pointer_in(rect, center, 240)?;
    d.press()?;
    d.move_pointer_in(rect, center - 90, 240)?;
    d.move_pointer_in(rect, target, 240)?;
    d.release()?;

    fixture::until("release restores the exact preview widths", || {
        Ok(columns(rig, shells)? == held
            && rig.divider_at(window, target)?
            && marker()? == Some(wrapped))
    })?;
    println!("Remote grids {initial:?} to {held:?}, mark {original:?} to {wrapped:?}");
    rig.screenshot(Some(window), "delayed-split.png")?;

    Ok((target, held))
}

pub(super) fn layouts(rig: &Rig, window: u64, panes: &Hosted) -> Result<()> {
    let d = &rig.display;
    let measure = |name: &str, previous: Option<GridSize>| -> Result<GridSize> {
        let shell = rig.resized_shell(name, previous)?;
        ensure!(
            shell.pid == panes.main,
            "Focus changed while measuring {name}"
        );
        rig.screenshot(Some(window), &format!("{name}.png"))?;
        Ok(shell.size)
    };

    let pane_list = |name: &str, size: GridSize| -> Result<()> {
        fixture::until(name, || rig.has_color(window, [0x39, 0x39, 0x39], 2_000))?;
        ensure!(rig.pty_size(panes.main)? == size);
        rig.screenshot(Some(window), &format!("{name}.png"))
    };

    let click = |x, y| -> Result<()> {
        d.move_pointer(window, x, y)?;
        d.click()
    };

    rig.pick_pane(window, "main")?;
    let comfortable = measure("comfortable", None)?;

    let [x, y] = desktop::accessibility::leftmost(rig, "Pane actions")?;
    click(x, y)?;
    rig.accessible(&["More actions…"])?;
    rig.screenshot(Some(window), "pane-actions.png")?;

    d.keys(&["alt+f"])?;
    let zoomed = measure("zoom", Some(comfortable))?;
    ensure!(zoomed.columns > comfortable.columns);
    click(144, 22)?;
    ensure!(measure("zoom-restored", Some(zoomed))? == comfortable);

    d.move_pointer(window, 400, 120)?;
    d.scroll_horizontal(160.0)?;
    let undocked = measure("sidebar-swipe-hidden", Some(comfortable))?;
    ensure!(undocked.rows == comfortable.rows && undocked.columns > comfortable.columns);

    click(56, 22)?;
    ensure!(measure("sidebar-button-restored", Some(undocked))? == comfortable);
    d.click()?;
    ensure!(measure("sidebar-button-hidden", Some(comfortable))? == undocked);
    d.click()?;
    ensure!(measure("sidebar-button-restored-in-place", Some(undocked))? == comfortable);

    d.keys(&["alt+s"])?;
    ensure!(measure("sidebar-key-hidden", Some(comfortable))? == undocked);
    d.scroll_horizontal(-160.0)?;
    ensure!(measure("sidebar-swipe-restored", Some(undocked))? == comfortable);

    d.keys(&["alt+z"])?;
    let focused = measure("focus", Some(comfortable))?;
    ensure!(focused.rows >= comfortable.rows && focused.columns > comfortable.columns);

    d.move_pointer(window, 400, 120)?;
    d.scroll_horizontal(-160.0)?;
    pane_list("focus-sidebar", focused)?;
    click(80, 92)?;
    rig.expect_shell(panes.second, "select pane in Focus Mode sidebar")?;

    rig.pick_pane(window, "main")?;
    let right = d.geometry(window)?.width;
    d.move_pointer(window, right - 24, 8)?;
    thread::sleep(Duration::from_millis(200));
    ensure!(measure("focus-mouse-controls", None)? == focused);
    click(right - 24, 22)?;
    ensure!(measure("focus-restored", Some(focused))? == comfortable);

    d.resize(window, 570, 710)?;
    let narrow = measure("narrow", Some(comfortable))?;
    ensure!(narrow.columns > comfortable.columns);
    rig.pick_pane(window, "Shell 3")?;
    rig.expect_shell(panes.third, "pane picker in a narrow tab")?;

    rig.pick_pane(window, "main")?;
    rig.palette("New tab")?;
    let ops = rig.shell_pid("terminal in new tab")?;
    ensure!(ops != panes.main);
    rename_tab(rig, window)?;

    click(100, 22)?;
    rig.cmd("Main")?;
    rig.expect_shell(panes.main, "narrow title switches to Main")?;

    d.move_pointer(window, 90, 22)?;
    d.press()?;
    let moved = d.move_pointer(window, 25, 22);
    d.release()?;
    moved?;
    rig.expect_shell(ops, "drag switches to new tab")?;

    d.keys(&["alt+bracketleft"])?;
    rig.pick_pane(window, "main")?;
    d.keys(&["alt+z"])?;
    let narrow_focus = measure("focus-narrow", Some(narrow))?;
    ensure!(narrow_focus.rows > narrow.rows && narrow_focus.columns == narrow.columns);

    d.keys(&["alt+s"])?;
    pane_list("focus-sidebar-narrow", narrow_focus)?;
    d.keys(&["alt+z"])?;
    ensure!(measure("focus-narrow-restored", Some(narrow_focus))? == narrow);

    println!("PASS · wide, narrow and Focus Mode layouts preserve shell identity");
    Ok(())
}

fn rename_tab(rig: &Rig, window: u64) -> Result<()> {
    let d = &rig.display;
    rig.palette("Rename tab")?;
    rig.accessible(&["Tab name…"])?;
    d.keys(&["ctrl+a"])?;
    rig.cmd("Release")?;
    let renamed = |name: &str| rig.saved_view(|view| view.has_tab(name));
    fixture::until("save the new tab name", || renamed("Release"))?;

    rig.palette("Rename tab")?;
    rig.accessible(&["Tab name…"])?;
    d.type_text("Release", 4)?;
    d.keys(&["Home"])?;
    d.type_text("Night ", 4)?;
    d.keys(&["shift+Home"])?;
    rig.screenshot(Some(window), "rename-selection.png")?;

    d.keys(&["End", "Left", "Delete"])?;
    rig.cmd("es")?;
    fixture::until("edit tab name at the caret", || renamed("Night Releases"))?;

    Ok(())
}

fn disposable_tabs(rig: &Rig, window: u64, local: &Local) -> Result<()> {
    let d = &rig.display;
    d.keys(&["alt+l"])?;
    rig.expect_shell(local.second, "focus before creating a disposable tab")?;

    d.keys(&["alt+shift+w"])?;
    thread::sleep(Duration::from_millis(200));
    rig.screenshot(Some(window), "tab-picker.png")?;
    d.move_pointer(window, 390, 80)?;
    d.click()?;
    let disposable = rig.shell_pid("shell created from tab picker")?;
    ensure!(disposable != local.main && disposable != local.second);

    d.move_pointer(window, 243, 656)?;
    let before = rig.local_panes()?;
    d.press()?;
    let opened = fixture::wait("one pane before pointer release", WAIT, || {
        let opened = rig
            .local_panes()?
            .difference(&before)
            .cloned()
            .collect::<Vec<_>>();
        Ok((!opened.is_empty()).then_some(opened))
    });
    d.release()?;

    let opened = opened?;
    ensure!(opened.len() == 1);
    let new_pid = rig.shell_pid("press creates a distinct shell")?;
    ensure!(![disposable, local.main, local.second].contains(&new_pid));
    ensure!(rig.local_panes()?.difference(&before).eq(&opened));

    let server = rig.server_pid()?;
    let delayed = |action, name, expected: Pid| -> Result<()> {
        let path = rig.path(name);
        desktop::while_pid_paused(server, || {
            rig.palette(action)?;
            rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&path)))?;
            ensure!(
                !path.exists(),
                "Input reached a shell before {action} completed"
            );
            Ok(())
        })?;

        ensure!(
            desktop::parse_pid(&fixture::nonempty(&path, action)?)? == expected,
            "Wrong shell after {action}"
        );

        Ok(())
    };

    rig.palette("Close pane")?;
    fixture::until("the pane closes", || {
        Ok(rig.shell_pid("focus after the close")? == disposable)
    })?;
    delayed("Undo close", "local-undo-pid", new_pid)?;
    rig.screenshot(Some(window), "local-undo-restored.png")?;

    let exit = |pid: Pid| -> Result<()> {
        rig.cmd("exit")?;
        fixture::until("shell exited", || {
            Ok(!Path::new("/proc").join(pid.to_string()).exists())
        })?;
        thread::sleep(Duration::from_millis(200));
        Ok(())
    };

    exit(new_pid)?;
    exit(disposable)?;
    rig.expect_shell(local.second, "focus returned to live tab")?;
    exit(local.second)?;
    rig.expect_shell(local.main, "focus returned to remaining split")?;

    d.keys(&["alt+shift+w", "alt+t"])?;
    let shortcut = rig.shell_pid("new tab shortcut in picker")?;
    ensure!(shortcut != local.main);
    exit(shortcut)
}

pub(super) fn tabs(rig: &Rig, local: &Local) -> Result<()> {
    let d = &rig.display;
    let (mut app, window) = rig.open(&[])?;
    d.resize(window, 430, 680)?;
    disposable_tabs(rig, window, local)?;

    d.keys(&["alt+t"])?;
    rig.shell_pid("shell in Tab 2")?;
    d.keys(&["alt+t"])?;
    let third = rig.shell_pid("shell in Tab 3")?;

    d.keys(&["alt+shift+w"])?;
    thread::sleep(Duration::from_millis(200));
    d.move_pointer(window, 31, 190)?;
    d.press()?;
    let dragged = (|| -> Result<()> {
        d.move_pointer(window, 31, 168)?;
        thread::sleep(Duration::from_millis(120));
        d.move_pointer(window, 31, 123)?;
        thread::sleep(Duration::from_millis(120));
        Ok(())
    })();
    d.release()?;
    dragged?;

    thread::sleep(Duration::from_millis(200));
    rig.screenshot(Some(window), "tab-reorder.png")?;
    d.keys(&["Escape"])?;
    rig.expect_shell(third, "shell in moved tab")?;
    app.stop()?;

    let (_app, window) = rig.open(&[])?;
    rig.expect_shell(third, "moved tab reopened")?;
    d.keys(&["alt+bracketright"])?;
    rig.expect_shell(local.main, "next tab follows saved order")?;
    d.keys(&["alt+1"])?;
    rig.expect_shell(third, "tab shortcut follows saved order")?;

    d.keys(&["alt+u"])?;
    rig.expect_shell(local.main, "back focuses the previous tab")?;
    d.keys(&["alt+i"])?;
    rig.expect_shell(third, "forward restores focus")?;

    d.resize(window, 1000, 700)?;
    let set_title = "printf '\\033]2;Repeated shell title\\007'; sleep 15";
    rig.cmd(set_title)?;
    d.keys(&["alt+2"])?;
    rig.cmd(set_title)?;
    thread::sleep(Duration::from_millis(200));
    rig.screenshot(Some(window), "sidebar-matching-shell-titles.png")?;

    d.keys(&["alt+o"])?;
    d.type_text("Tab 3", 16)?;
    rig.screenshot(Some(window), "pane-picker-other-tab.png")?;
    d.keys(&["Return", "ctrl+c"])?;
    rig.expect_shell(third, "pane search focuses another tab")?;

    d.keys(&["alt+2", "alt+p"])?;
    d.type_text("Tab 3", 16)?;
    d.keys(&["Return"])?;
    rig.expect_shell(third, "command search opens Tab 3")?;
    d.keys(&["alt+2", "ctrl+c"])?;

    println!("PASS · one pane per press, tab and pane exit, and persisted tab drag order");
    Ok(())
}
