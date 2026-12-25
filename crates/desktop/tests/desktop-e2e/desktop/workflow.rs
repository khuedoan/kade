mod layout;
mod tools;

use super::{Release, Rig, ShellGeometry, upload};
use crate::fixture::{self, WAIT};
use crate::mesh::{Mode, Route};
use anyhow::{Result, ensure};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use nix::unistd::Pid;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::Path;
use std::thread;
use std::time::Duration;

struct Local {
    main: Pid,
    second: Pid,
}

struct Hosted {
    main: Pid,
    second: Pid,
    third: Pid,
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_e2e() -> Result<()> {
    use anyhow::Context as _;

    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let local = rig.local().context("Local desktop")?;

    rig.start_host(None)?;
    let directory = rig.session_dir();
    rig.hosted(
        &[
            "--host-dir",
            directory.to_str().context("Invalid session path")?,
        ],
        true,
    )?;

    layout::tabs(&rig, &local)?;
    println!("PASS · terminal reattachment, ordered splits, host pane discovery, and shell input");

    Ok(())
}

pub(crate) fn run_mesh(route: &Route) -> Result<()> {
    let mut rig = Rig::try_new()?;
    rig.start_host(Some(route))?;
    let (ticket, _publisher, _relay) = route.publish(&rig)?;
    let args = ["--iroh", &ticket];

    match route.mode {
        Mode::Delayed => rig.delayed(&args),
        Mode::UploadOutage => upload::upload_outage(&rig, &args),
        Mode::Direct | Mode::Relay => rig.hosted(&args, false),
    }
}

impl Rig {
    fn window_chrome(&self, window: u64) -> Result<()> {
        let display = &self.display;
        let before = display.geometry(window)?;
        self.screenshot(Some(window), "client-decorations-wide.png")?;
        display.move_pointer_in(before, 92, 22)?;
        display.press()?;

        // Sway starts the move only after Kade handles the press and requests it.
        let mut delta = 0;
        let moving = fixture::until("moving the window from its toolbar", || {
            let rect = display.geometry(window)?;
            if rect.x > before.x && rect.y > before.y {
                return Ok(true);
            }

            delta = (delta + 4).min(64);
            display.move_pointer_in(before, 92 + delta, 22 + delta)?;
            Ok(false)
        });

        display.release()?;
        moving?;
        let moved = display.geometry(window)?;

        let mut x = moved.width - 2;
        let y = moved.height / 2;
        display.move_pointer_in(moved, x, y)?;
        display.press()?;

        // Sway can receive the press before Kade requests the resize. Keep dragging
        // with the button held until the window gets smaller.
        let resized = fixture::until("resizing the window from its right edge", || {
            if display.geometry(window)?.width < moved.width {
                return Ok(true);
            }

            x = x.saturating_sub(4);
            display.move_pointer_in(moved, x, y)?;
            Ok(false)
        });

        display.release()?;
        resized?;

        display.capture(Some(display.geometry(window)?), Path::new("-"))?;
        display.resize(window, before.width, before.height)?;
        println!("PASS · moving and resizing the client-decorated Wayland window");

        Ok(())
    }

    fn picker_under_load(&self, window: u64) -> Result<()> {
        let d = &self.display;
        let flood_pid = self.path("flood-pid");
        let flood_done = self.path("flood-done");
        self.cmd(&format!(
            "timeout 10s yes 'terminal output' & job=$!; echo $job > {}; wait $job; touch {}",
            fixture::shell_path(&flood_pid),
            fixture::shell_path(&flood_done)
        ))?;
        let producer = super::parse_pid(&fixture::nonempty(
            &flood_pid,
            "desktop output load starts",
        )?)?;

        let checked = (|| -> Result<()> {
            d.keys(&["alt+o"])?;
            fixture::wait(
                "pane picker renders during sustained PTY output",
                Duration::from_secs(4),
                || Ok(self.picker_has_selection(window, 70)?.then_some(())),
            )?;

            ensure!(
                !flood_done.exists(),
                "Output ended before the picker rendered"
            );
            d.keys(&["Escape"])
        })();

        fixture::stop_output(producer, checked)?;
        fixture::until("output producer exits", || Ok(flood_done.exists()))
    }

    fn composed_input(&self, window: u64) -> Result<()> {
        let d = &self.display;
        let composed = self.path("composed");
        let compose_ready = self.path("compose-ready");
        self.cmd(&format!(
            "touch {}; IFS= read -r composed; printf '%s' \"$composed\" > {}",
            fixture::shell_path(&compose_ready),
            fixture::shell_path(&composed)
        ))?;
        fixture::until("shell ready for composed text", || {
            Ok(compose_ready.exists())
        })?;

        d.keys_with_delay(
            &["dead_acute", "v", "space", "dead_acute", "e", "Return"],
            55,
        )?;
        ensure!(fixture::nonempty(&composed, "composed text in the terminal")? == "´v é");

        let captured = self.capture_input(window, "events", || {
            d.keys_with_delay(&["a", "dead_acute", "e"], 70)
        })?;
        ensure!(
            captured == "a\x1b[97;1:3ué".as_bytes(),
            "Unexpected Kitty key events: {captured:?}"
        );

        println!("PASS · Compose and Kitty key release during live terminal input");
        Ok(())
    }

    fn local(&self) -> Result<Local> {
        use std::os::unix::fs::MetadataExt as _;

        let d = &self.display;
        let (mut app, window) = self.open(&[])?;
        fixture::until("the server of this computer", || {
            Ok(super::is_socket(&self.local_endpoint()))
        })?;
        let main = self.shell_pid("typing into the native terminal")?;
        self.window_chrome(window)?;

        let state_path = self.saved_layout()?;
        let snapshot = File::open(&state_path)?;

        d.keys(&["alt+o", "Escape"])?;
        self.expect_shell(main, "pane picker returns to the live terminal")?;

        let saved = snapshot.metadata()?;
        let current = fs::metadata(&state_path)?;
        ensure!(
            (saved.dev(), saved.ino()) == (current.dev(), current.ino()),
            "Picker replaced the saved layout"
        );

        self.picker_under_load(window)?;
        self.composed_input(window)?;

        self.palette("Split pane right")?;
        fixture::until("second local terminal", || {
            Ok(self.local_panes()?.len() == 2)
        })?;
        thread::sleep(Duration::from_millis(300));
        d.keys(&["alt+equal"])?;
        let second = self.shell_pid("typing in a new pane")?;
        ensure!(second != main);

        d.resize(window, 1000, 700)?;
        let before_path = self.path("before-drag");
        let after_path = self.path("during-drag");
        self.cmd(&format!(
            "before=$(stty size); echo $$ $before > {}; \
             while [ \"$(stty size)\" = \"$before\" ]; do sleep 0.05; done; \
             echo $$ $(stty size) > {}",
            fixture::shell_path(&before_path),
            fixture::shell_path(&after_path)
        ))?;
        let before: ShellGeometry =
            fixture::nonempty(&before_path, "size before divider drag")?.parse()?;
        ensure!(before.pid == second);

        let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
        let divider = sidebar + (d.geometry(window)?.width - sidebar) * 45 / 100;
        let saved_split = || -> Result<bool> {
            let snapshot: Value = serde_json::from_slice(&fs::read(&state_path)?)?;
            Ok(
                snapshot["state"]["structure"]["windows"][0]["layout"]["tree"]["r"]
                    .as_f64()
                    .is_some_and(|r| r > 0.5),
            )
        };

        d.move_pointer(window, divider, 280)?;
        d.press()?;
        let dragged = d.move_pointer(window, divider + 104, 280).and_then(|()| {
            let size = fixture::nonempty(&after_path, "PTY size changes with the mouse held down")?;
            ensure!(
                !saved_split()?,
                "Dragging committed the layout before release"
            );
            Ok(size)
        });

        d.release()?;
        let after: ShellGeometry = dragged?.parse()?;
        ensure!(after.pid == before.pid);
        ensure!(after.size.columns < before.size.columns);
        fixture::until("the released split is on disk before SIGTERM", saved_split)?;
        app.stop()?;

        let (mut app, window) = self.open(&[])?;
        d.resize(window, 1000, 700)?;
        fixture::wait("reattached split restores the PTY size", WAIT, || {
            let resumed = self.shell_geometry("resumed")?;
            ensure!(
                resumed.pid == after.pid,
                "Reattachment selected another shell {resumed:?}"
            );
            Ok((resumed.size == after.size).then_some(()))
        })?;

        d.keys(&["alt+h"])?;
        d.move_pointer(window, 24, 22)?;
        d.click()?;
        app.exited_cleanly()?;

        let (mut app, _) = self.open(&[])?;
        self.expect_shell(main, "restoring the pane focused at close")?;
        app.stop()?;

        println!(
            "PASS · dragging a splitter resizes the same shell and the layout survives restart"
        );

        Ok(Local { main, second })
    }

    fn hosted(&self, args: &[&str], check_layout: bool) -> Result<()> {
        let d = &self.display;
        let (mut app, window) = self.open(args)?;
        fixture::until("native window attached to host", || {
            Ok(self.viewers()?.values().any(|count| *count == 1))
        })?;
        let main = self.shell_pid("host shell input")?;

        self.pick_result(window, "alt+p", "Split pane right")?;
        fixture::until("two hosted terminals", || Ok(self.viewers()?.len() == 2))?;
        let second = self.shell_pid("shell input in second pane")?;

        self.pick_result(window, "alt+p", "Split down")?;
        fixture::until("three hosted terminals", || Ok(self.viewers()?.len() == 3))?;
        let third = self.shell_pid("shell input in third pane")?;

        let panes = Hosted {
            main,
            second,
            third,
        };

        if check_layout {
            layout::layouts(self, window, &panes)?;
        }

        let group = &self.host_sessions()?[0].name;
        let outside = "host-only";
        let detached: TerminalBinding = serde_json::from_str(&self.cli(&["block", "new", group])?)?;
        self.cli(&["block", "rename", &detached.name, outside])?;
        let marker = self.path("host-only-pid");
        self.cli(&[
            "send",
            "--submit",
            &detached.name,
            &format!("echo $$ > {}", fixture::shell_path(&marker)),
        ])?;
        let outside_pid = super::parse_pid(&fixture::nonempty(&marker, "host-created pane")?)?;
        ensure!(self.viewers()?.get(&outside_pid) == Some(&0));
        let snapshot: WorkspaceSnapshot = serde_json::from_str(&self.cli(&["api", "catalog"])?)?;
        let main = snapshot
            .catalog
            .process("main")
            .ok_or_else(|| anyhow::anyhow!("Main is missing"))?;
        let tab = snapshot
            .windows
            .into_iter()
            .find(|t| t.layout.blocks.contains(&main.block))
            .ok_or_else(|| anyhow::anyhow!("Main window is missing"))?;
        self.cli(&[
            "block",
            "place",
            &detached.process.block.to_string(),
            &tab.id.to_string(),
            "right",
        ])?;

        d.keys(&["alt+o"])?;
        d.type_text(outside, 4)?;
        fixture::until("host pane listed in picker", || {
            self.picker_has_selection(window, 70)
        })?;
        self.screenshot(Some(window), "host-pane-picker.png")?;
        d.keys(&["Return"])?;
        self.expect_shell(outside_pid, "desktop attaches a host-created pane")?;

        self.pick_pane(window, if check_layout { "main" } else { "Shell 3" })?;
        let expected = if check_layout {
            panes.main
        } else {
            panes.third
        };
        self.expect_shell(expected, "focus applied before close")?;
        app.stop()?;

        let (_app, window) = self.open(args)?;
        self.expect_shell(expected, "reopen hosted workspace")?;

        self.display.keys(&["alt+shift+w"])?;
        fixture::until("the tab picker shows host tabs", || {
            self.picker_has_selection(window, 70)
        })?;
        d.keys(&["Escape"])?;

        if check_layout {
            tools::exercise(self, window)?;
        }

        Ok(())
    }

    fn pick_pane(&self, window: u64, label: &str) -> Result<()> {
        self.pick_result(window, "alt+o", label)
    }

    fn find_text(&self, window: u64, needle: &str) -> Result<()> {
        self.display.keys(&["ctrl+shift+f"])?;
        self.display.type_text(needle, 4)?;
        self.display.keys(&["Return"])?;

        fixture::until(&format!("the terminal selects {needle:?}"), || {
            self.has_color(window, super::SELECTION, 500)
        })
    }

    fn expect_text(&self, window: u64, needle: &str) -> Result<()> {
        let matched = self.find_text(window, needle);
        self.screenshot(Some(window), &format!("match-{needle}.png"))?;
        matched?;

        self.display.keys(&["Escape", "ctrl+shift+c"])?;
        self.display.expect_clipboard(needle)
    }

    fn delayed(&self, args: &[&str]) -> Result<()> {
        let d = &self.display;
        let (mut app, window) = self.open(args)?;
        fixture::until("first delayed Iroh attachment", || {
            Ok(self.viewers()?.values().any(|count| *count == 1))
        })?;
        let main = self.shell_pid("input reaches first shell")?;

        self.pick_result(window, "alt+p", "Split pane right")?;
        fixture::until("both Iroh panes attach", || {
            Ok(self.viewers()?.values().sum::<usize>() == 2)
        })?;
        let sibling = self.shell_pid("input reaches second shell")?;
        ensure!(sibling != main);

        let shells = [main, sibling];
        let (divider, saved) = layout::delayed_split(self, window, shells)?;

        d.keys(&["alt+h"])?;
        let ready = self.path("ready");
        let ordered = self.path("ordered");
        let release = self.path("release");
        let finish = self.path("finish");
        let _release_shell = Release([release.clone(), finish.clone()]);

        self.cmd(&format!(
            ": > {}; for i in 1 2 3; do IFS= read -r line; printf '%s\\n' \"$line\"; done > {}; \
             while [ ! -f {} ]; do printf 'busy\\n'; sleep .02; done; \
             printf 'mesh-%s' replay-; while [ ! -f {} ]; do sleep .02; done; printf 'proof\\n'",
            fixture::shell_path(&ready),
            fixture::shell_path(&ordered),
            fixture::shell_path(&release),
            fixture::shell_path(&finish)
        ))?;
        fixture::until("first shell is ready for ordered input", || {
            Ok(ready.exists())
        })?;

        for line in ["alpha", "beta", "gamma"] {
            self.cmd(line)?;
        }

        fixture::until("all three lines arrive through Iroh", || {
            Ok(fs::read_to_string(&ordered)
                .unwrap_or_default()
                .lines()
                .count()
                >= 3)
        })?;
        ensure!(fs::read_to_string(ordered)? == "alpha\nbeta\ngamma\n");

        d.keys(&["alt+l"])?;
        self.cmd("printf 'mesh-sibling-%s\\n' \"$$\"")?;
        self.expect_text(window, &format!("mesh-sibling-{sibling}"))?;
        ensure!(!release.exists());

        d.focus(window)?;
        d.keys(&["alt+F4"])?;
        app.exited_cleanly()?;
        let pids = |count| BTreeMap::from([(main, count), (sibling, count)]);
        fixture::until("both shells outlive client", || {
            Ok(self.viewers()? == pids(0))
        })?;

        fs::write(&release, [])?;
        fixture::until("output from detached shell", || {
            Ok(self.cli(&["capture", "main"])?.contains("mesh-replay-"))
        })?;

        let (_app, window) = self.open(args)?;
        fixture::until("both panes reattach over Iroh", || {
            Ok(self.viewers()? == pids(1))
        })?;

        d.keys(&["alt+h"])?;
        self.expect_text(window, "mesh-replay-")?;
        fs::write(&finish, [])?;
        self.expect_text(window, "mesh-replay-proof")?;

        fixture::until("the saved divider restores both PTY widths", || {
            Ok(self.divider_at(window, divider)? && layout::columns(self, shells)? == saved)
        })?;
        self.screenshot(Some(window), "delayed-restored.png")?;
        self.expect_shell(main, "reattached shell accepts input")?;

        println!(
            "PASS · delayed Iroh preserves input order, pane responsiveness, and shell identity"
        );

        Ok(())
    }
}
