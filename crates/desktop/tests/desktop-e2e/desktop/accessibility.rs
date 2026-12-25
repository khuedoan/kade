use super::Rig;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::window::TiledLayout;
use nix::unistd::Pid;
use std::cmp::Ordering;
use std::fs;

impl Rig {
    fn accessibility_query(&self, args: &[&str]) -> Result<String> {
        fixture::text(
            self.display
                .cmd("python3")
                .args(["-c", include_str!("accessibility.py")])
                .args(args),
        )
    }

    pub(super) fn accessible(&self, args: &[&str]) -> Result<()> {
        self.accessibility_query(args).map(|_| ())
    }

    pub(super) fn forget_picker(&self, window: u64, query: &str) -> Result<()> {
        self.palette("Forget saved host")?;
        self.accessible(&["Select a machine to forget…"])?;
        self.filter_picker(window, query)
    }

    pub(super) fn remote_hosts(&self) -> Result<()> {
        self.palette("Manage machines")?;
        self.accessible(&["Find a machine…"])
    }

    fn accessible_files(&self, window: u64, shell: Pid) -> Result<()> {
        let mut listing = String::from("\x1b[2J\x1b[H");
        for index in 0..130 {
            let file = format!("{index}.txt");
            fs::write(self.path(&file), "text")?;
            listing.push_str(&file);
            listing.push(' ');
        }

        let last = self.path("last.png");
        let color = [144, 69, 214];
        image::RgbImage::from_pixel(160, 120, image::Rgb(color)).save(&last)?;
        listing.push_str("last.png\r\n");
        fs::write(self.path("listing"), listing)?;
        self.cmd("cd && cat listing")?;

        let grid = self.pty_size(shell)?;
        self.palette("Preview visible file")?;
        self.accessible(&[self.path("0.txt").to_str().unwrap()])?;
        self.display.type_text("last.png", 4)?;
        self.accessible(&[last.to_str().unwrap(), "press"])?;
        fixture::until("the last file opens through AT-SPI", || {
            self.has_color(window, color, 4000)
        })?;
        ensure!(self.pty_size(shell)? == grid, "preview resized the shell");

        self.accessible(&["Open in pane", "press"])?;
        self.accessible(&["File pane last.png"])?;
        fixture::until(
            "the image shares the window with the original terminal",
            || Ok(self.pty_size(shell)? != grid && self.has_color(window, color, 4000)?),
        )?;
        self.screenshot(Some(window), "file-pane.png")?;

        self.accessible(&["Zoom file pane", "press"])?;
        self.accessible(&["Restore file pane"])?;
        fixture::until("zoom keeps the selected image visible", || {
            self.has_color(window, color, 4000)
        })?;
        self.screenshot(Some(window), "file-pane-zoom.png")?;
        self.accessible(&["Restore file pane", "press"])?;
        self.accessible(&["Close file pane", "press"])?;
        fixture::until("closing the document restores the same terminal", || {
            Ok(self.pty_size(shell)? == grid && !self.has_color(window, color, 4000)?)
        })?;
        self.expect_shell(shell, "input still reaches the original shell")
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_accessible_shortcuts() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config(
        r#"local actions = {}
        for n = 1, 40 do
            actions[string.format("Menu item %02d", n)] = function()
                return { send = 'echo $$ ' .. n .. ' > "$HOME/access-action"\r' }
            end
        end
        return {actions = actions}"#,
    )?;

    let (_app, window) = rig.open(&[])?;
    rig.accessible(&["Command palette", "description", "Alt+Shift+;"])?;
    let pid = rig.attached_shell()?;
    rig.accessible(&["Command palette", "press"])?;
    fixture::until("AT-SPI opens the command palette", || {
        rig.picker_has_selection(window, 70)
    })?;

    rig.display.type_text("Menu item", 5)?;
    rig.accessible(&["Menu item 01"])?;
    rig.display.keys_with_delay(&["Down"; 39], 5)?;
    rig.accessible(&["Menu item 40", "press"])?;
    let result = fixture::nonempty(&rig.path("access-action"), "last menu action")?;
    ensure!(
        result == format!("{pid} 40\n"),
        "unexpected menu result {result:?}"
    );

    rig.accessible_files(window, pid)?;

    rig.write_config(
        r#"return {shortcuts = {bindings = {
        ["alt+shift+;"] = false,
        ["alt+p"] = false,
        ["alt+;"] = false,
        ["alt+shift+n"] = "window.new",
    }}}"#,
    )?;

    rig.accessible(&["Command palette", "description", ""])?;
    rig.accessible(&["New tab", "description", "Alt+Shift+N"])?;
    rig.accessible(&["New tab", "press"])?;
    fixture::until("accessible button opens a tab", || {
        Ok(rig.local_panes()?.len() == 2)
    })?;
    let second = rig.shell_pid("the second shell")?;
    ensure!(pid != second);
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(pid, "the original shell")?;

    Ok(())
}

const HOST: &str = "Build machine";
const LOCAL: &str = "This computer";

pub(super) fn leftmost(rig: &Rig, button: &str) -> Result<[u32; 2]> {
    let pos = rig.accessibility_query(&[button, "leftmost"])?;
    Ok(serde_json::from_str(&pos)?)
}

pub(super) fn center(rig: &Rig, host: &str, button: &str) -> Result<[u32; 2]> {
    let pos = rig.accessibility_query(&[host, "center", button])?;
    Ok(serde_json::from_str(&pos)?)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_sidebar_drops_use_the_tab_or_session_under_the_pointer() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open(&["--local"])?;
    let d = &rig.display;

    let name_tab = |name: &str| -> Result<()> {
        rig.cmd(r"printf '\033]2;~\007'")?;
        rig.palette("Rename tab")?;
        rig.accessible(&["Tab name…"])?;
        d.keys(&["ctrl+a"])?;
        rig.cmd(name)?;
        rig.accessible(&[&format!("{name} ~"), "selected"])
    };

    let drag = |from: &str, to: &str| -> Result<()> {
        let [x, y] = center(&rig, from, from)?;
        let [tx, ty] = center(&rig, to, to)?;

        d.move_pointer(window, x, y)?;
        d.press()?;
        d.move_pointer(window, x + 12, y)?;
        d.move_pointer(window, tx, ty)?;
        d.move_pointer(window, tx + 1, ty)?;
        d.release()
    };

    let first = rig.attached_shell()?;
    rig.expect_shell(first, "first local shell")?;
    name_tab("Logs")?;
    rig.palette("Rename session")?;
    rig.accessible(&["Find a session…"])?;
    d.keys(&["Return"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Atlas")?;

    d.keys(&["alt+t"])?;
    let second = rig.shell_pid("second local shell")?;
    name_tab("Build")?;

    drag("Logs ~", "Build ~")?;
    fixture::until("the active shell follows the reordered tab", || {
        rig.saved_view(|v| v.active_tab() == v.host_tab(0) && v.has_tab("Build"))
    })?;
    rig.expect_shell(second, "dragging a background tab does not activate it")?;

    rig.accessible(&["New session", "description", "Alt+; → P → N"])?;
    rig.accessible(&["New session", "press"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Release")?;
    let report = rig.shell_pid("shell in Release")?;
    name_tab("Report")?;

    drag("Build ~", "Report ~")?;
    d.keys(&["alt+1"])?;
    rig.expect_shell(second, "a tab in a different session cannot reorder Atlas")?;

    drag("Report ~", "Atlas")?;
    fixture::until("a drop on a session name moves the tab", || {
        rig.saved_view(|v| v.session(2).is_some_and(|s| s.name == "Atlas"))
    })?;

    rig.palette("Filter sidebar")?;
    d.type_text("release", 4)?;
    rig.accessible(&[
        "New tab in Release",
        "without",
        "Collapse group",
        "Expand group",
        "Report ~",
    ])?;
    rig.accessible(&["Clear sidebar filter", "press"])?;

    drag("Logs ~", "Release")?;
    fixture::until("an empty session accepts a tab", || {
        rig.saved_view(|v| v.session(2).is_some_and(|s| s.name == "Release"))
    })?;

    d.keys(&["alt+2"])?;
    rig.expect_shell(report, "the shell moved to Atlas")?;
    d.keys(&["alt+3"])?;
    rig.expect_shell(first, "the shell moved to Release")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_host_order_and_collapse_survive_restart() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    rig.start_host(None)?;
    let directory = rig.session_dir();
    let args = [
        "--host-dir",
        directory.to_str().context("Invalid host path")?,
        "--local",
    ];

    let (mut app, window) = rig.open(&args)?;
    let pid = rig.shell_pid("initial hosted shell")?;
    let d = &rig.display;

    let [x, y] = center(&rig, HOST, "Drag to reorder host")?;
    let [tx, ty] = center(&rig, LOCAL, LOCAL)?;
    ensure!(y < ty, "expected the hosted shell first, got {y} and {ty}");

    d.move_pointer(window, x, y)?;
    d.press()?;
    d.move_pointer(window, x, y + 10)?;
    d.move_pointer(window, tx, ty)?;
    d.release()?;
    let local_first = || Ok(center(&rig, LOCAL, LOCAL)?[1] < center(&rig, HOST, HOST)?[1]);
    fixture::until("the host moves below the local machine", local_first)?;

    rig.accessible(&[LOCAL, "press"])?;
    rig.accessible(&["Kade · This computer"])?;
    ensure!(rig.shell_pid("local shell")? != pid);

    let [x, y] = center(&rig, HOST, "Collapse group")?;
    d.move_pointer(window, x, y)?;
    d.click()?;
    center(&rig, HOST, "Expand group")?;

    d.keys(&["alt+F4"])?;
    app.exited_cleanly()?;

    let (_app, window) = rig.open(&args)?;
    let [x, y] = center(&rig, HOST, "Expand group")?;
    ensure!(local_first()?, "restart lost the sidebar order");
    center(&rig, LOCAL, "Collapse group")?;

    d.move_pointer(window, x, y)?;
    d.click()?;
    center(&rig, HOST, "Collapse group")?;
    rig.accessible(&[HOST, "press"])?;
    rig.accessible(&["Kade · Build machine"])?;
    rig.expect_shell(pid, "restored hosted shell")?;

    Ok(())
}

const COLUMN: &str = "Divider between left and upper";
const ROW: &str = "Divider between upper and lower";

fn named_split(rig: &Rig) -> Result<[Pid; 3]> {
    let rename = |name| -> Result<Pid> {
        let pid = rig.shell_pid(name)?;
        rig.palette("Rename pane")?;
        rig.cmd(name)?;
        Ok(pid)
    };

    let left = rename("left")?;
    rig.palette("Split pane right")?;
    let upper = rename("upper")?;
    rig.palette("Split down")?;
    let lower = rename("lower")?;
    rig.accessible(&[ROW])?;
    Ok([left, upper, lower])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_accessible_split_limits_resize_the_original_local_shells() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.display.resize(window, 1200, 800)?;
    let [left, upper, lower] = named_split(&rig)?;

    for (limit, order) in [("minimum", Ordering::Less), ("maximum", Ordering::Greater)] {
        let left_width = rig.pty_size(left)?.columns;
        let upper_width = rig.pty_size(upper)?.columns;
        let lower_width = rig.pty_size(lower)?.columns;
        rig.accessible(&[COLUMN, "set", limit])?;
        fixture::until("both columns resize after the accessible action", || {
            let left_now = rig.pty_size(left)?.columns;
            let upper_now = rig.pty_size(upper)?.columns;
            let lower_now = rig.pty_size(lower)?.columns;
            Ok(left_now.cmp(&left_width) == order
                && upper_now.cmp(&upper_width) == order.reverse()
                && lower_now.cmp(&lower_width) == order.reverse()
                && upper_now == lower_now)
        })?;

        let top = rig.pty_size(upper)?;
        let bottom = rig.pty_size(lower)?;
        rig.accessible(&[ROW, "set", limit])?;
        fixture::until("both rows resize after the accessible action", || {
            let upper_now = rig.pty_size(upper)?;
            let lower_now = rig.pty_size(lower)?;
            Ok(upper_now.rows.cmp(&top.rows) == order
                && lower_now.rows.cmp(&bottom.rows) == order.reverse()
                && upper_now.columns == top.columns
                && lower_now.columns == bottom.columns)
        })?;
    }
    rig.expect_shell(lower, "resizing did not change focus")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_accessible_splitters_resize_the_shell_and_host() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open_host()?;
    rig.display.resize(window, 1200, 800)?;
    rig.shell_pid("initial hosted shell")?;
    rig.display.keys(&["alt+t"])?;

    named_split(&rig)?;
    let before = rig.shell_geometry("before")?;

    rig.accessible(&[COLUMN, "set", "0.60"])?;
    let narrow = fixture::wait(
        "the right column shrinks without changing rows",
        WAIT,
        || {
            let after = rig.shell_geometry("narrow")?;
            ensure!(after.pid == before.pid && after.size.rows == before.size.rows);
            Ok((after.size.columns < before.size.columns).then_some(after))
        },
    )?;

    rig.accessible(&[ROW, "set", "0.40"])?;
    fixture::until("the bottom shell grows without changing columns", || {
        let after = rig.shell_geometry("tall")?;
        ensure!(after.pid == narrow.pid && after.size.columns == narrow.size.columns);
        Ok(after.size.rows > narrow.size.rows)
    })?;

    fixture::until("the host stores both divider positions", || {
        Ok(rig.host_tabs()?.iter().any(|tab| {
            matches!(&tab.layout.tree, TiledLayout::Split { ratio, second, .. }
                if ratio.percent() == 60 && matches!(**second, TiledLayout::Split { ratio, .. } if ratio.percent() == 40))
        }))
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_menu_targets_the_clicked_tab() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open(&[])?;
    let d = &rig.display;
    let first = rig.shell_pid("initial shell")?;

    rig.cmd(r"printf '\033]2;~\007'")?;
    rig.cmd(r"printf '\033]7501;state=blocked:msg=UmVhZHk/\007'")?;

    d.keys(&["alt+t"])?;
    let second = rig.shell_pid("second shell")?;
    ensure!(first != second);
    rig.cmd(r"printf '\033]2;~\007'")?;

    rig.accessible(&["~", "description", "Blocked · Ready?"])?;

    let menu = || -> Result<()> {
        let [row, _] = fixture::wait("the second tab stays active", WAIT, || {
            rig.sidebar_tabs::<2>(window, 1)
        })?;
        d.move_pointer(window, 80, row)?;
        d.right_click()
    };

    menu()?;
    rig.accessible(&["Mute tab", "press"])?;
    rig.accessible(&["Muted · ~", "description", ""])?;

    menu()?;
    rig.accessible(&["Unmute tab"])?;
    rig.accessible(&["Mark tab unread", "press"])?;
    rig.accessible(&["● Muted · ~"])?;

    menu()?;
    rig.accessible(&["Mark tab read"])?;
    d.keys(&["Escape"])?;
    rig.expect_shell(second, "untouched shell")?;

    rig.accessible(&["Tab actions", "press"])?;
    rig.accessible(&["Mute tab"])?;
    d.keys(&["Escape"])?;

    menu()?;
    rig.accessible(&["Open tab", "press"])?;
    rig.accessible(&["Muted · ~", "selected"])?;
    rig.expect_shell(first, "the requested shell")?;

    rig.accessible(&["Tab actions", "press"])?;
    rig.accessible(&["Unmute tab", "press"])?;
    rig.accessible(&["~", "description", "Blocked · Ready?"])?;
    rig.cmd(r"printf '\033]7501;state=clear\007'")?;
    rig.accessible(&["~", "description", ""])?;

    rig.palette("Filter sidebar")?;
    d.type_text("nothing matches this", 4)?;
    rig.accessible(&["No matching hosts or tabs"])?;
    rig.accessible(&["Clear sidebar filter", "press"])?;
    fixture::wait(
        "clearing restores both tabs and the selection",
        WAIT,
        || rig.sidebar_tabs::<2>(window, 0),
    )?;
    rig.expect_shell(first, "input after clearing the filter")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_describes_the_highest_visible_activity() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, _window) = rig.open(&["--local"])?;
    let first = rig.shell_pid("initial shell")?;

    rig.cmd(r"printf '\033]2;~\007'")?;
    rig.palette("Rename tab")?;
    rig.accessible(&["Tab name…"])?;
    rig.display.keys(&["ctrl+a"])?;
    rig.cmd("Compile")?;

    let description = |state: &str| rig.accessible(&["Compile ~", "description", state]);
    rig.cmd(r"printf '\033]7501;state=working:progress=42\007'")?;
    description("Working · 42%")?;

    rig.palette("Split right")?;
    let second = rig.shell_pid("second pane")?;
    ensure!(second != first);
    rig.cmd(r"printf '\033]2;~\007\033]7501;state=blocked:kind=question:msg=UmVhZHk/\007'")?;
    description("Pane 2 of 2 · Question for you · Ready?")?;

    rig.display.keys(&["alt+n"])?;
    rig.expect_shell(first, "the working pane has focus")?;
    description("Pane 1 of 2 · Question for you · Ready?")?;

    rig.write_config("return { workspace = { activity_indicators = { blocked = false } } }")?;
    description("Pane 1 of 2 · Working · 42%")?;
    rig.write_config("return { workspace = { tab_indicators = false } }")?;
    description("Pane 1 of 2")?;
    rig.write_config("return {}")?;
    description("Pane 1 of 2 · Question for you · Ready?")?;

    rig.display.keys(&["alt+n"])?;
    rig.expect_shell(second, "the blocked pane has focus")?;
    rig.cmd(r"printf '\033]7501;state=clear\007'")?;
    description("Pane 2 of 2 · Working · 42%")?;

    rig.display.keys(&["alt+n"])?;
    rig.expect_shell(first, "the original pane has focus")?;
    rig.cmd(r"printf '\033]7501;state=clear\007'")?;
    description("Pane 1 of 2")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_session_picker_reports_activity() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let directory = rig.session_dir();
    let (_app, window) = rig.open(&[
        "--local",
        "--host-dir",
        directory.to_str().context("Invalid host path")?,
    ])?;
    let first = rig.shell_pid("first local tab")?;

    rig.cli(&["session", "new", "Atlas"])?;
    let remote = rig.session_tab("Atlas")?;
    rig.accessible(&["Atlas"])?;

    rig.palette("Rename session")?;
    rig.accessible(&["Find a session…"])?;
    rig.display.keys(&["Return"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Atlas")?;
    rig.cmd(r"printf '\033]7501;state=working:progress=42\007'")?;

    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("second local tab")?;
    ensure!(second != first);
    rig.cmd(r"printf '\033]7501;state=blocked:kind=question:msg=UmVhZHk/\007'")?;

    rig.display.keys(&["alt+s", "alt+m"])?;
    rig.accessible(&["Find a session…"])?;
    let report = |text| rig.accessible(&["Atlas", "description", text]);
    report("This computer · Question for you · Ready?")?;
    report(HOST)?;

    rig.cli(&[
        "send",
        "--submit",
        &remote.layout.blocks[0].to_string(),
        r"printf '\033]7501;state=working:progress=18\007'",
    ])?;
    report("Build machine · Working · 18%")?;
    rig.accessible(&["All tabs", "selected"])?;
    rig.screenshot(Some(window), "session-picker-activity.png")?;

    rig.display.keys(&["Return"])?;
    rig.accessible(&["Find a tab…"])?;
    rig.display.keys(&["Escape", "alt+m"])?;
    rig.accessible(&["Find a session…"])?;
    rig.accessible(&["All tabs", "selected"])?;

    rig.write_config("return { workspace = { activity_indicators = { blocked = false } } }")?;
    report("This computer · Working · 42%")?;
    rig.write_config("return {}")?;
    report("This computer · Question for you · Ready?")?;

    rig.display.keys(&["Escape"])?;
    rig.palette("Mute tab")?;
    rig.display.keys(&["alt+m"])?;
    report("This computer · Working · 42%")?;
    report("Build machine · Working · 18%")?;

    rig.write_config("return { workspace = { tab_indicators = false } }")?;
    report(LOCAL)?;
    report(HOST)?;

    rig.filter_picker(window, LOCAL)?;
    rig.display.keys(&["Return", "alt+m"])?;
    rig.accessible(&["Find a session…"])?;
    rig.accessible(&["Atlas", "selected"])?;
    rig.screenshot(Some(window), "session-picker-current.png")?;
    rig.display.keys(&["Escape"])?;
    rig.expect_shell(second, "session status updates preserve input focus")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_activity_sidebar_follows_split_panes() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open(&["--local"])?;
    let d = &rig.display;
    let first = rig.attached_shell()?;
    rig.expect_shell(first, "first local shell")?;

    rig.palette("Rename session")?;
    rig.accessible(&["Find a session…"])?;
    d.keys(&["Return"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Atlas")?;
    rig.cmd(r"printf '\033]7501;state=working:app=Compile:progress=42\007'")?;

    rig.palette("Split right")?;
    let second = rig.shell_pid("second local shell")?;
    ensure!(second != first);
    rig.cmd(r"printf '\033]7501;state=blocked:app=Review:kind=question:msg=UmVhZHk/\007'")?;

    rig.palette("Filter sidebar")?;
    rig.cmd("missing-tab")?;
    rig.accessible(&["No matching hosts or tabs"])?;

    let bell = center(&rig, "Show Activity sidebar", "Show Activity sidebar")?;
    d.move_pointer(window, bell[0], bell[1])?;
    d.click()?;
    rig.accessible(&[
        "Review",
        "description",
        "This computer · Atlas · Question for you · Ready?",
    ])?;
    rig.accessible(&[
        "Compile",
        "description",
        "This computer · Atlas · Working · 42%",
    ])?;
    rig.accessible(&["Review", "selected"])?;
    let [x, y] = center(&rig, "Compile", "Compile")?;
    ensure!(center(&rig, "Review", "Review")?[1] < y);
    rig.screenshot(Some(window), "activity-sidebar-split.png")?;

    d.move_pointer(window, x, y)?;
    d.click()?;
    rig.expect_shell(first, "the working pane accepts input after a click")?;
    rig.cmd(r"printf '\033]7501;state=done:app=Compile\007'")?;
    rig.accessible(&["Compile", "description", "This computer · Atlas · Done"])?;
    rig.accessible(&["Compile", "selected"])?;

    d.keys(&["alt+a"])?;
    rig.accessible(&["Find activity…"])?;
    rig.cmd("blocked")?;
    rig.expect_shell(second, "Activity search still selects a blocked pane")?;
    rig.accessible(&["Review", "selected"])?;

    rig.palette("Mute tab")?;
    rig.accessible(&[
        "No processes are reporting activity",
        "without",
        "Compile",
        "Review",
    ])?;
    rig.palette("Unmute tab")?;
    rig.accessible(&["Review", "selected"])?;

    rig.cmd(r"printf '\033]7501;state=clear\007'")?;
    rig.expect_shell(second, "clearing activity keeps the same pane active")?;
    rig.accessible(&["Compile", "without", "Review"])?;

    ensure!(bell == center(&rig, "Show tab sidebar", "Show tab sidebar")?);
    d.move_pointer(window, bell[0], bell[1])?;
    d.click()?;
    rig.accessible(&["No matching hosts or tabs"])?;
    rig.accessible(&["Clear sidebar filter", "press"])?;
    rig.accessible(&["Show Activity sidebar", "without", "Clear sidebar filter"])?;
    rig.expect_shell(second, "returning to tabs preserves focus")?;

    let report = || -> Result<()> {
        rig.palette("Rename pane")?;
        rig.cmd("Builder")?;
        rig.cmd(r"printf '\033]7501;state=working:app=Deploy\007'")
    };

    report()?;
    rig.palette("Mute tab")?;
    d.keys(&["alt+t"])?;
    let third = rig.shell_pid("another copy of Deploy in a new tab")?;
    ensure!(third != second);
    report()?;

    rig.palette("Toggle Activity sidebar")?;
    rig.accessible(&["2 · Builder · Deploy", "selected"])?;
    rig.accessible(&["2 · Builder · Deploy", "without", "1 · Builder · Deploy"])?;
    rig.palette("Toggle Activity sidebar")?;

    d.keys(&["alt+a"])?;
    rig.accessible(&["1 · Builder · Deploy"])?;
    rig.accessible(&["2 · Builder · Deploy", "press"])?;

    rig.accessible(&["Show Activity sidebar", "without", "Find activity…"])?;
    rig.expect_shell(third, "the same numbered task receives input from search")
}

fn check_accessible_filters(rig: &Rig) -> Result<()> {
    let choose = |option: &str| {
        rig.accessible(&["Machines and filters", "press"])?;
        rig.accessible(&[option, "press"])
    };

    choose("Online machines")?;
    rig.accessible(&["Machines and filters", "selected"])?;

    choose("Show Build machine")?;
    rig.accessible(&["LocalCheck", "without", "Deploy"])?;
    choose("Show only Build machine")?;
    rig.accessible(&["Deploy", "without", "LocalCheck"])?;
    choose("All machines")?;
    rig.accessible(&["LocalCheck", "selected"])?;
    rig.accessible(&["Deploy"])?;

    choose("Group by session")?;
    rig.accessible(&["Build machine · Release", "without", "Blocked"])?;
    choose("Group by priority")?;
    rig.accessible(&["Blocked"])?;

    rig.cmd(r"printf '\033]7501;state=idle:app=LocalCheck\007'")?;
    rig.accessible(&["Idle"])?;
    choose("Show idle processes")?;
    rig.accessible(&["Deploy", "without", "LocalCheck", "Idle"])?;
    choose("Show idle processes")?;
    rig.accessible(&["LocalCheck", "selected"])?;

    rig.cmd(r"printf '\033]7501;state=working:app=LocalCheck:progress=60\007'")?;
    rig.accessible(&["Working"])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_activity_sidebar_switches_hosts() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let directory = rig.session_dir();
    let (_app, window) = rig.open(&[
        "--local",
        "--host-dir",
        directory.to_str().context("Invalid host path")?,
    ])?;
    rig.display.resize(window, 1120, 720)?;
    rig.accessible(&["Kade · This computer"])?;
    let original = rig.shell_pid("local shell")?;
    rig.cmd(r"printf '\033]7501;state=working:app=LocalCheck:progress=60\007'")?;

    rig.cli(&["session", "new", "Release"])?;
    let tab = rig.session_tab("Release")?;
    rig.cli(&[
        "send",
        "--submit",
        &tab.layout.blocks[0].to_string(),
        r"export JOB=release; printf '\033]7501;state=blocked:app=Deploy:msg=UmVhZHk/\007'",
    ])?;

    rig.display.keys(&["alt+s", "alt+a"])?;
    rig.accessible(&["Find activity…"])?;
    rig.display.keys(&["Escape"])?;
    rig.palette("Toggle Activity sidebar")?;
    rig.accessible(&["LocalCheck", "selected"])?;
    rig.accessible(&[
        "Deploy",
        "description",
        "Build machine · Release · Blocked · Ready?",
    ])?;
    check_accessible_filters(&rig)?;
    rig.expect_shell(original, "filter actions preserve the active shell")?;

    rig.accessible(&["Deploy", "press"])?;
    rig.accessible(&["Deploy", "selected"])?;
    ensure!(rig.shell("job", "$JOB", "remote shell")?.trim() == "release");
    rig.screenshot(Some(window), "activity-sidebar-hosts.png")?;

    rig.accessible(&["LocalCheck", "press"])?;
    rig.accessible(&["LocalCheck", "selected"])?;
    rig.expect_shell(original, "return to the local shell")?;

    rig.write_config(
        r#"return { theme = { mode = "light" }, workspace = {
        sidebar_width = 160, sidebar_position = "right", activity_indicators = { working = false },
    } }"#,
    )?;
    rig.accessible(&["Sidebar width", "range", "160", "160", "480", "8"])?;
    rig.accessible(&["Deploy", "without", "LocalCheck"])?;
    rig.screenshot(Some(window), "activity-sidebar-narrow.png")?;

    rig.accessible(&["More", "press"])?;
    rig.accessible(&["Show tab sidebar", "press"])?;
    rig.accessible(&[LOCAL])?;
    rig.palette("Toggle Activity sidebar")?;
    rig.accessible(&["Deploy"])?;

    rig.palette("Filter sidebar")?;
    rig.cmd("missing-tab")?;
    rig.accessible(&["No matching hosts or tabs"])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_program_header_keeps_the_pane_menu_visible() -> Result<()> {
    use image::GenericImageView as _;

    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;

    let theme = |mode| {
        rig.write_config(&format!(
            r##"return {{
                workspace = {{ pane_headers = true }},
                terminal = {{ padding_x = 4, padding_y = 4 }},
                theme = {{ mode = "{mode}", dark = {{ muted = "#e0e0e0" }},
                    light = {{ muted = "#202020" }} }}
            }}"##
        ))
    };

    theme("dark")?;
    let (_app, window) = rig.open_host()?;
    let d = &rig.display;
    d.move_pointer(window, 300, 300)?;
    let original = rig.fitted_shell("plain")?;

    let report = |fields: &str| {
        rig.cli(&[
            "send",
            "--submit",
            "main",
            &format!(r"printf '\033]7501;state=done{fields}\007'"),
        ])
    };

    let [x, y] = center(&rig, "Pane actions", "Pane actions")?;
    let check = |shade: u8| -> Result<()> {
        report(&format!(
            ":padding=32:header={shade:02x}{shade:02x}{shade:02x}"
        ))?;
        let image = fixture::wait("the program colors the pane header", WAIT, || {
            let image = rig.pixels(window)?;
            Ok((image.get_pixel(x - 9, y - 9).0 == [shade; 3]).then_some(image))
        })?;

        let ink = image
            .view(x - 9, y - 9, 18, 18)
            .pixels()
            .filter(|(_, _, p)| p.0[0].abs_diff(shade) > 100)
            .count();
        ensure!(
            ink >= 6,
            "Menu on {shade:02x} at {x},{y} has only {ink} contrasting pixels"
        );

        Ok(())
    };

    check(0xe0)?;
    let padded = rig.resized_shell("padded", Some(original.size))?;
    ensure!(
        padded.pid == original.pid
            && padded.size.columns < original.size.columns
            && padded.size.rows < original.size.rows
    );

    theme("light")?;
    check(0x20)?;

    report("")?;
    let restored = rig.resized_shell("no-padding", Some(padded.size))?;
    assert_eq!(restored, original);
    fixture::until("clearing the program color restores the header", || {
        let pixel = rig.pixels(window)?.get_pixel(x - 9, y - 9).0;
        Ok(pixel != [0xe0; 3] && pixel != [0x20; 3])
    })?;

    d.move_pointer(window, x, y)?;
    d.click()?;
    rig.accessible(&["Split right", "press"])?;
    fixture::until("the split attaches both shells", || {
        Ok(rig.viewers()?.values().filter(|count| **count > 0).count() == 2)
    })?;

    d.move_pointer(window, 300, 300)?;
    let half = rig.shell_geometry("right")?;
    ensure!(half.pid != original.pid && half.size.columns < original.size.columns);

    rig.accessible(&["Zoom pane", "description", "Alt+F"])?;
    rig.accessible(&["Zoom pane", "press"])?;
    let zoom = rig.resized_shell("zoomed", Some(half.size))?;
    ensure!(zoom.pid == half.pid && zoom.size.columns > half.size.columns);
    rig.accessible(&["Restore splits", "description", "Alt+F"])?;
    rig.accessible(&["Restore splits", "press"])?;
    assert_eq!(rig.resized_shell("unzoom", Some(zoom.size))?, half);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pane_selectors_follow_the_hosted_shell_after_a_swap() -> Result<()> {
    const BUILD: &str = "Focus pane · Build";
    const LOGS: &str = "Focus pane · Logs";

    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config(
        r#"return { workspace = {
            compact = true, sidebar_position = "right", reveal_toolbar_on_hover = false,
        } }"#,
    )?;

    let (_app, window) = rig.open_host()?;
    let d = &rig.display;
    d.resize(window, 1100, 700)?;
    rig.shell_pid("the initial shell")?;

    d.keys(&["alt+t"])?;
    let build = rig.pane_shell("the first pane in a shared tab")?;
    rig.palette("Rename pane")?;
    rig.cmd("Build")?;

    rig.palette("Split pane right")?;
    let logs = rig.pane_shell("the second pane in the shared tab")?;
    assert_ne!(build.pid, logs.pid);
    rig.palette("Rename pane")?;
    rig.cmd("Logs")?;

    let ordered = |first, second| {
        fixture::until("the host records the pane order", || {
            Ok(rig.host_tabs()?.iter().any(|entry| {
                let mut order = Vec::new();
                entry
                    .layout
                    .tree
                    .visit_panes(|i| order.push(entry.layout.blocks[usize::from(i)]));
                order == [first, second]
            }))
        })
    };
    ordered(build.block, logs.block)?;

    d.keys(&["alt+z", "alt+s"])?;
    rig.accessible(&[LOGS, "selected"])?;
    let [x, y] = center(&rig, BUILD, BUILD)?;
    let [tx, ty] = center(&rig, LOGS, LOGS)?;
    ensure!(
        x > 550 && tx > 550 && y < ty,
        "pane list must be on the right in host order"
    );

    d.move_pointer(window, x, y)?;
    d.press()?;
    d.move_pointer(window, x, y + 10)?;
    d.move_pointer(window, tx, ty)?;
    d.release()?;

    ordered(logs.block, build.block)?;
    rig.accessible(&[BUILD, "selected"])?;
    ensure!(center(&rig, LOGS, LOGS)?[1] < center(&rig, BUILD, BUILD)?[1]);

    rig.accessible(&[LOGS, "press"])?;

    // AT-SPI queues the click. Wait for the sidebar to close before Wayland sends keys.
    rig.accessible(&["Show sidebar", "without", BUILD, LOGS])?;
    rig.expect_shell(logs.pid, "Focus Mode selects the original log shell")?;

    d.keys(&["alt+z"])?;
    d.resize(window, 550, 700)?;
    rig.accessible(&[LOGS, "selected"])?;
    ensure!(center(&rig, LOGS, LOGS)?[0] < center(&rig, BUILD, BUILD)?[0]);

    rig.accessible(&[BUILD, "press"])?;
    rig.accessible(&[BUILD, "selected"])?;
    rig.expect_shell(
        build.pid,
        "the compact control selects the original build shell",
    )?;

    ordered(logs.block, build.block)
}
