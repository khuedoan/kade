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
