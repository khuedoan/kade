use super::Rig;
use super::accessibility::leftmost;
use super::catalog::{self, HostTerminal};
use crate::fixture::{self, Process, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::WindowView;
use nix::unistd::Pid;
use std::fs;
use std::path::Path;

struct Hosts<'test> {
    rig: &'test Rig,
    app: &'test Process,
    window: u64,
    socket: &'test Path,
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_cross_host_sessions() -> Result<()> {
    with_hosts(
        Some("return {workspace={close_confirmation='always'}}"),
        |hosts| {
            hosts.sidebar()?;
            hosts.activity()?;
            hosts.navigation()
        },
    )
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_remote_tab_controls_use_the_reviewed_shell() -> Result<()> {
    with_hosts(
        Some("return {workspace={close_confirmation='always'}}"),
        |hosts| hosts.review_close(),
    )
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_idle_remote_close_keeps_the_typing_shell() -> Result<()> {
    with_hosts(None, |hosts| {
        let rig = hosts.rig;
        let first = rig.shell_pid("the original machine is ready")?;
        let tab: WindowView =
            serde_json::from_str(&hosts.remote(&["window", "new", "--focus=false"])?)?;
        hosts.remote(&["window", "rename", &tab.id.to_string(), "Remote idle"])?;
        let catalog: WorkspaceSnapshot = serde_json::from_str(&hosts.remote(&["api", "catalog"])?)?;
        let terminal = hosts.terminal(catalog::terminal_name(&catalog, tab.layout.blocks[0])?)?;
        let [x, y] = leftmost(rig, "Close tab Remote idle")?;
        rig.display.move_pointer(hosts.window, x, y)?;
        rig.display.click()?;
        fixture::until("the idle remote tab closes without a prompt", || {
            let catalog: WorkspaceSnapshot =
                serde_json::from_str(&hosts.remote(&["api", "catalog"])?)?;
            Ok(catalog.windows.iter().all(|entry| entry.id != tab.id))
        })?;
        ensure!(!hosts.on_second()?, "the idle close switched machines");
        rig.expect_shell(first, "the idle close kept the first shell")?;
        rig.accessible(&["Undo close", "press"])?;
        fixture::until("the Undo button returns to the exact remote shell", || {
            let catalog: WorkspaceSnapshot =
                serde_json::from_str(&hosts.remote(&["api", "catalog"])?)?;
            Ok(hosts.on_second()?
                && catalog.windows.iter().any(|entry| entry.id == tab.id)
                && hosts.terminal(&terminal.name)?.pid == terminal.pid)
        })?;
        rig.expect_shell(terminal.pid, "Undo connects to the restored remote shell")
    })
}

fn with_hosts(config: Option<&str>, run: impl FnOnce(Hosts<'_>) -> Result<()>) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;

    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    if let Some(config) = config {
        rig.write_config(config)?;
    }
    rig.start_host(None)?;
    let rig = &rig;
    let d = &rig.display;

    let another = rig.path("second-host");
    fs::DirBuilder::new().mode(0o700).create(&another)?;
    let socket = another.join("tty.sock");
    let _host = Process::spawn(
        d.cmd(fixture::bin("kade")?)
            .env("KADE_TEST_HOST", "second")
            .env("KADE_HOST_NAME", "second-host")
            .arg("host")
            .env("KADE_SOCKET", &socket),
    )?;
    fixture::until("second private host", || Ok(super::is_socket(&socket)))?;

    let local = rig.session_dir();
    let (app, window) = rig.open(&[
        "--host-dir",
        local.to_str().context("Invalid host path")?,
        "--host-dir",
        another.to_str().context("Invalid host path")?,
    ])?;

    let hosts = Hosts {
        rig,
        app: &app,
        window,
        socket: &socket,
    };

    run(hosts)
}

impl Hosts<'_> {
    fn remote(&self, args: &[&str]) -> Result<String> {
        fixture::text(
            self.rig
                .display
                .cmd(fixture::bin("kade")?)
                .env("KADE_SOCKET", self.socket)
                .args(args),
        )
    }

    fn terminal(&self, name: &str) -> Result<HostTerminal> {
        catalog::terminal_rows(&self.remote(&["terminals"])?)?
            .into_iter()
            .find(|row| row.name == name)
            .with_context(|| format!("Missing terminal {name} on second host"))
    }

    fn on_second(&self) -> Result<bool> {
        let mut windows = self
            .rig
            .display
            .windows()?
            .into_iter()
            .filter(|w| w.pid == Some(self.app.0.id()));

        let window = windows.next().context("Missing application window")?;
        ensure!(
            window.id == self.window && windows.next().is_none(),
            "Switching hosts must keep one window"
        );

        Ok(window.name.as_deref() == Some("Kade · second-host"))
    }

    fn select_first(&self) -> Result<()> {
        if self.on_second()? {
            self.rig.palette("Previous host")?;
        }

        fixture::until("first host is selected", || Ok(!self.on_second()?))
    }

    fn second_tab_action(&self, action: &str, first: Pid) -> Result<()> {
        self.rig.display.right_click()?;
        self.rig.accessible(&[action])?;
        ensure!(
            !self.on_second()?,
            "Opening the {action} menu changed hosts"
        );
        self.rig.accessible(&[action, "press"])?;
        self.rig.accessible(&["Pane actions", "without", action])?;
        ensure!(!self.on_second()?, "{action} changed hosts");
        self.rig
            .expect_shell(first, &format!("{action} keeps the original shell"))?;
        Ok(())
    }

    fn sidebar(&self) -> Result<()> {
        let rig = self.rig;
        let d = &rig.display;
        let window = self.window;

        let check = |expected: &str| -> Result<()> {
            let host = rig.shell(
                "selected-host",
                "${KADE_TEST_HOST:-first}",
                "input reaches selected host",
            )?;
            assert_eq!(host.trim(), expected);
            Ok(())
        };

        check("first")?;
        d.resize(window, 1056, 660)?;
        let tabs = fixture::wait("the first host tab is selected", WAIT, || {
            rig.sidebar_tabs::<2>(window, 0)
        })?;
        rig.screenshot(Some(window), "host-sidebar.png")?;

        for selected in [1, 0] {
            d.move_pointer(window, 85, tabs[selected])?;
            d.click()?;
            d.move_pointer(window, 600, 300)?;
            fixture::until("sidebar opens the selected host in place", || {
                Ok(self.on_second()? == (selected == 1)
                    && rig.sidebar_tabs::<2>(window, selected)?.is_some())
            })?;
        }

        check("first")?;
        let first = rig.shell_pid("first machine before the remote tab action")?;
        for action in ["Mute tab", "Unmute tab"] {
            let tabs = fixture::wait("the first host is visible", WAIT, || {
                rig.sidebar_tabs::<2>(window, 0)
            })?;
            d.move_pointer(window, 85, tabs[1])?;
            self.second_tab_action(action, first)?;
        }
        rig.palette("Next host")?;
        fixture::until("second host is selected", || self.on_second())?;
        check("second")
    }

    fn activity(&self) -> Result<()> {
        let rig = self.rig;
        let ready = rig.path("activity-job-ready");
        let marker = rig.path("activity-job-input");
        self.remote(&["session", "new", "Automation"])?;
        let job = self.remote(&[
            "run",
            "--session",
            "Automation",
            "--",
            "/bin/sh",
            "-c",
            &format!(
                "printf '\\033]7501;state=blocked:app=SecondaryJob\\007'; touch {}; \
                 IFS= read -r line; printf '%s' \"$line\" > {}",
                fixture::shell_path(&ready),
                fixture::shell_path(&marker)
            ),
        ])?;
        fixture::until("job reports activity", || Ok(ready.exists()))?;

        self.select_first()?;
        rig.display.keys(&["alt+a"])?;
        rig.filter_picker(self.window, "SecondaryJob")?;
        rig.screenshot(Some(self.window), "cross-host-activity.png")?;
        rig.display.keys(&["Return"])?;
        fixture::until("Activity opens the job on the second host", || {
            Ok(self.on_second()? && self.terminal(job.trim())?.attachments == 1)
        })?;

        rig.cmd("cross-host-input")?;
        assert_eq!(
            fixture::nonempty(&marker, "input in selected Activity pane")?,
            "cross-host-input"
        );

        Ok(())
    }

    fn review_close(&self) -> Result<()> {
        let rig = self.rig;
        let d = &rig.display;
        d.resize(self.window, 1056, 660)?;
        let first = rig.shell_pid("the original machine is ready")?;
        let local = rig.host_tabs()?;
        let tab: WindowView =
            serde_json::from_str(&self.remote(&["window", "new", "--focus=false"])?)?;
        self.remote(&["window", "rename", &tab.id.to_string(), "Remote build"])?;
        let catalog = || -> Result<WorkspaceSnapshot> {
            Ok(serde_json::from_str(&self.remote(&["api", "catalog"])?)?)
        };
        let terminal = self.terminal(catalog::terminal_name(&catalog()?, tab.layout.blocks[0])?)?;
        let listed =
            || -> Result<bool> { Ok(catalog()?.windows.iter().any(|entry| entry.id == tab.id)) };

        let [_, y] = leftmost(rig, "Close tab Remote build")?;
        d.move_pointer(self.window, 80, y)?;
        d.right_click()?;
        rig.accessible(&["Rename tab", "press"])?;
        rig.accessible(&["Tab name…"])?;
        d.keys(&["ctrl+a"])?;
        rig.cmd("Reviewed")?;
        fixture::until("rename applies only to the remote tab", || {
            Ok(catalog()?
                .windows
                .iter()
                .any(|entry| entry.id == tab.id && entry.layout.name == "Reviewed"))
        })?;
        self.select_first()?;
        let button = "Close tab Reviewed";
        let [x, y] = leftmost(rig, button)?;
        d.move_pointer(self.window, x, y)?;
        d.click()?;
        rig.accessible(&["Close tab?"])?;
        ensure!(!self.on_second()? && listed()?);
        d.keys(&["Escape"])?;
        rig.accessible(&[button, "without", "Close tab?"])?;
        ensure!(listed()? && !self.on_second()?);
        rig.expect_shell(first, "cancel keeps the original shell")?;
        let [_, y] = leftmost(rig, button)?;
        d.move_pointer(self.window, 80, y)?;
        d.middle_click()?;
        rig.accessible(&["Close tab?"])?;
        ensure!(!self.on_second()? && listed()?);
        d.keys(&["Tab", "Return"])?;
        fixture::until("the exact remote tab closes", || Ok(!listed()?))?;
        ensure!(!self.on_second()?, "the reviewed close switched machines");
        rig.expect_shell(first, "confirmation keeps the original shell")?;
        rig.accessible(&["Undo close"])?;
        rig.palette("Undo close")?;
        fixture::until("Undo restores the remote shell", || {
            Ok(
                self.on_second()?
                    && listed()?
                    && self.terminal(&terminal.name)?.pid == terminal.pid,
            )
        })?;
        rig.expect_shell(terminal.pid, "Undo returns to the reviewed remote shell")?;
        self.select_first()?;
        rig.expect_shell(first, "the original local shell is unchanged")?;
        assert_eq!(rig.host_tabs()?, local);
        Ok(())
    }

    fn navigation(&self) -> Result<()> {
        let rig = self.rig;
        let d = &rig.display;
        let tab: WindowView = serde_json::from_str(&self.remote(&["window", "new"])?)?;
        self.remote(&[
            "window",
            "rename",
            &tab.id.to_string(),
            "Remote verification tab",
        ])?;
        let snapshot = serde_json::from_str(&self.remote(&["api", "catalog"])?)?;
        let terminal = self.terminal(catalog::terminal_name(&snapshot, tab.layout.blocks[0])?)?;

        self.select_first()?;
        let first = rig.shell_pid("first machine before the remote tab action")?;
        for action in ["Mute tab", "Unmute tab"] {
            d.keys(&["alt+shift+w"])?;
            rig.filter_picker(self.window, "Remote verification")?;
            let center = d.geometry(self.window)?.width / 2;
            d.move_pointer(self.window, center, 116)?;
            self.second_tab_action(action, first)?;
        }
        d.keys(&["alt+p"])?;
        rig.filter_picker(self.window, "Remote verification")?;
        rig.screenshot(Some(self.window), "cross-host-tab.png")?;
        d.keys(&["Return"])?;
        fixture::until("tab picker opens the hosted tab in the same window", || {
            Ok(self.on_second()? && self.terminal(&terminal.name)?.attachments == 1)
        })?;
        rig.expect_shell(terminal.pid, "typing into the remote tab")?;

        d.keys(&["alt+u"])?;
        fixture::until("back focuses the previous host", || Ok(!self.on_second()?))?;
        d.keys(&["alt+i"])?;
        fixture::until("forward focuses the remote host", || self.on_second())?;
        rig.expect_shell(terminal.pid, "forward restores the remote pane")?;

        rig.cmd("printf '\\033]2;Cross-host pane beacon\\007'; IFS= read -r ignored")?;

        for shortcut in ["alt+p", "alt+o"] {
            self.select_first()?;
            rig.pick_result(self.window, shortcut, "Cross-host pane beacon")?;
            fixture::until("search focuses a pane in the other host", || {
                self.on_second()
            })?;
        }

        d.keys(&["Return"])?;
        rig.expect_shell(terminal.pid, "pane search preserves the shell")?;

        self.remote(&["session", "new", "Remote release"])?;
        self.remote(&["window", "session", "Remote release", &tab.id.to_string()])?;

        self.select_first()?;
        let [x, y] = leftmost(rig, "Remote release")?;
        d.move_pointer(self.window, x, y)?;
        d.right_click()?;
        rig.accessible(&["Rename session…"])?;
        ensure!(!self.on_second()?, "the session menu changed hosts");
        rig.accessible(&["Close session", "press"])?;
        rig.accessible(&["Close session?"])?;
        ensure!(!self.on_second()?, "the session review changed hosts");
        d.keys(&["Escape"])?;
        rig.accessible(&["Remote release", "without", "Close session?"])?;
        rig.expect_shell(
            first,
            "canceling the session close keeps the original shell",
        )?;
        rig.pick_session(self.window, "Remote release")?;
        fixture::until("session picker switches to the session's host", || {
            self.on_second()
        })?;
        rig.expect_shell(terminal.pid, "typing into the remote session")?;

        println!(
            "PASS · one window with two hosts, cross-host Activity and tab picker preserve shell identity"
        );

        Ok(())
    }
}
