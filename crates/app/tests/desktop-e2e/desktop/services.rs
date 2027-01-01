use super::Rig;
use crate::fixture::{self, Process};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::terminal::Activity;
use nix::unistd::Pid;
use serde_json::Value;
use std::path::PathBuf;
use std::{env, fs};

use super::interaction;

pub(super) struct Services {
    libexec: PathBuf,
    _provider: Process,
    _bus: Process,
}

impl Services {
    pub(super) fn start(rig: &mut Rig) -> Result<Self> {
        let socket = rig.path("bus");
        let atspi = PathBuf::from(env::var("KADE_TEST_ATSPI")?);
        let config = env::var("KADE_TEST_DBUS_CONFIG")?;
        let address = format!("unix:path={}", socket.display());

        let mut bus = Process::spawn(
            rig.display
                .cmd("dbus-daemon")
                .env("XDG_DATA_DIRS", atspi.join("../share"))
                .arg(format!("--config-file={config}"))
                .args(["--nofork", "--nopidfile", "--nosyslog"])
                .arg(format!("--address={address}")),
        )?;
        fixture::until("the private D-Bus socket", || {
            ensure!(bus.0.try_wait()?.is_none(), "Private D-Bus daemon stopped");
            Ok(super::is_socket(&socket))
        })?;
        fixture::set(&mut rig.display.env, "DBUS_SESSION_BUS_ADDRESS", address);

        let mut services = Process::spawn(
            rig.display
                .cmd("python3")
                .args(["-c", include_str!("services.py")])
                .arg(rig.root.path()),
        )?;
        fixture::until("the private desktop services", || {
            ensure!(services.0.try_wait()?.is_none(), "D-Bus fixture stopped");
            Ok(rig.path("ready").exists())
        })?;

        Ok(Self {
            libexec: atspi,
            _provider: services,
            _bus: bus,
        })
    }
}

impl Rig {
    pub(super) fn enable_accessibility(&mut self) -> Result<(Process, Services)> {
        let services = Services::start(self)?;
        self.accessible(&[])?;

        // A private bus has no user systemd instance to start the registry.
        let registry =
            Process::spawn(&mut self.display.cmd(services.libexec.join("at-spi2-registryd")))?;
        Ok((registry, services))
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_themes() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = Services::start(&mut rig)?;

    let theme = |mode: &str, contrast: bool| {
        rig.write_config(&format!(
            r##"return {{ theme = {{
        mode = "{mode}",
        dark = {{ background = "#141414", chrome = "#123455", auto_contrast = {contrast} }},
        light = {{ background = "#faf5dc", chrome = "#bedafa" }}
    }} }}"##
        ))
    };

    theme("dark", false)?;
    let (_app, window) = rig.open(&[])?;
    let pid = rig.shell_pid("themed shell")?;

    let check = |name: &str, background, chrome| {
        fixture::until(name, || {
            let pixels = rig.pixels(window)?;
            let has = |color, count| {
                pixels.pixels().filter(|p| p.0 == color).take(count).count() == count
            };
            Ok(has(background, 80000) && has(chrome, 3000))
        })
    };

    let dark = || check("dark terminal and toolbar", [20, 20, 20], [18, 52, 85]);
    let light = || {
        check(
            "light terminal and toolbar",
            [250, 245, 220],
            [190, 218, 250],
        )
    };

    dark()?;
    let block = r"\342\226\210";
    rig.cmd(&format!(
        r"printf '\033[38;2;240;170;70m{block}\033[38;2;32;32;32m{block}\033[38;2;70;170;240m{block}\033[0m\n'"
    ))?;

    let contrast = |name, minimum, maximum| {
        fixture::until(name, || {
            let pixels = rig.pixels(window)?;
            Ok(pixels.rows().any(|mut row| {
                row.any(|p| p.0 == [240, 170, 70])
                    && row.any(|p| {
                        let [r, g, b] = p.0;
                        r == g && g == b && (minimum..=maximum).contains(&r)
                    })
                    && row.any(|p| p.0 == [70, 170, 240])
            }))
        })
    };
    contrast("original low contrast text", 32, 32)?;

    theme("light", false)?;
    light()?;
    theme("system", true)?;
    dark()?;

    contrast("automatic contrast on already displayed text", 126, 255)?;

    let appearance = |mode| -> Result<()> {
        fixture::text(rig.display.cmd("dbus-send").args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "dev.kade.Test.SetAppearance",
            mode,
        ]))?;
        Ok(())
    };

    appearance("uint32:2")?;
    light()?;
    appearance("uint32:1")?;
    dark()?;
    rig.expect_shell(pid, "input after live theme changes")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_notifications() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = Services::start(&mut rig)?;
    rig.write_config(
        "return { workspace = {
            program_notifications = true,
            notification_states = { done = false, blocked = true, error = true },
            notification_sounds = { blocked = true }
        } }",
    )?;

    rig.start_host(None)?;
    let directory = rig.session_dir();
    let (_app, window) = rig.open(&["--host-dir", directory.to_str().unwrap(), "--local"])?;
    let pid = rig.shell_pid("host shell")?;

    let report = |state: &str, message: &str| -> Result<()> {
        let expected: Activity = serde_json::from_value(Value::from(state))?;
        rig.cli(&[
            "send",
            "--submit",
            "main",
            &format!(r"printf '\033]7501;state={state}{message}\007'"),
        ])?;
        fixture::until(&format!("host reports {state}"), || {
            Ok(interaction::activity(&rig)?
                .iter()
                .any(|row| row.pane == "main" && row.activity == expected))
        })
    };

    let away = || -> Result<()> {
        rig.palette("Next host")?;
        ensure!(rig.shell_pid("second host")? != pid);
        Ok(())
    };

    let notices = rig.path("notices");
    report("error", "")?;
    rig.palette("Mute tab")?;
    away()?;
    report("blocked", "")?;

    rig.palette("Previous host")?;
    rig.expect_shell(pid, "muted shell")?;
    rig.palette("Unmute tab")?;
    away()?;
    report("done", "")?;
    ensure!(
        !notices.exists(),
        "foreground, muted or disabled notification was shown"
    );

    report("blocked", ":msg=QnVpbGQgZmluaXNoZWQ=")?;
    let receipt = fixture::nonempty(&notices, "notification for the hidden host")?;
    let notice = check_notice(&receipt)?;
    ensure!(notice["body"] == "Blocked · Build finished", "{notice}");
    ensure!(
        notice["sound"] == "message-new-instant" && notice["silent"] == false,
        "{notice}"
    );

    report("error", "")?;
    let both = fixture::wait("an error after a blocked notice", fixture::WAIT, || {
        let text = fs::read_to_string(&notices)?;
        Ok((text.len() > receipt.len()).then_some(text))
    })?;
    let error = check_notice(
        both.strip_prefix(&receipt)
            .context("lost the blocked notice")?,
    )?;
    ensure!(error["body"] == "Failed", "{error}");

    report("blocked", "")?;
    activate_notice(&rig, window, pid, "Build machine")?;
    ensure!(
        fs::read_to_string(notices)? == both,
        "repeated blocked notification in the cooldown period"
    );

    Ok(())
}

fn check_notice(receipt: &str) -> Result<Value> {
    let notice: Value = serde_json::from_str(receipt)?;
    ensure!(
        notice["title"]
            .as_str()
            .is_some_and(|s| s.contains("Build machine")),
        "{notice}"
    );
    ensure!(notice["actions"][0] == "default", "{notice}");

    Ok(notice)
}

fn activate_notice(rig: &Rig, window: u64, pid: Pid, host: &str) -> Result<()> {
    fixture::text(rig.display.cmd("dbus-send").args([
        "--session",
        "--print-reply",
        "--dest=org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "dev.kade.Test.Activate",
    ]))?;

    fixture::until(
        "the reporting host is visible and the picker has closed",
        || {
            let visible = rig
                .display
                .windows()?
                .iter()
                .any(|w| w.id == window && w.name.as_deref().is_some_and(|s| s.contains(host)));
            Ok(visible && !rig.picker_has_selection(window, 70)?)
        },
    )?;

    rig.expect_shell(pid, "input in the reporting pane")?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_notifications_follow_the_host_across_windows() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = Services::start(&mut rig)?;
    rig.write_config("return { workspace = { program_notifications = true } }")?;
    rig.start_host(None)?;
    let dir = rig.session_dir();
    let (app, first) = rig.open(&["--host-dir", dir.to_str().unwrap(), "--local"])?;
    let main = rig.shell_pid("the reporting shell")?;
    rig.palette("Open tab in new window")?;
    let second = super::navigation::other_window(&rig, first, app.0.id())?;
    rig.display.focus(second)?;
    rig.expect_shell(main, "second window on the reporting host")?;
    rig.display.keys(&["alt+t"])?;
    let other = rig.shell_pid("a tab opened only in the second window")?;
    ensure!(main != other);
    rig.wait_for_tabs(2)?;
    let tabs = rig.host_tabs()?;
    let [original, job] = tabs.as_slice() else {
        anyhow::bail!("expected two tabs on the reporting host");
    };
    let pane = rig.terminal_name(job.layout.blocks[0])?;
    rig.palette("Mute tab")?;
    rig.palette("Mark tab unread")?;
    let marked = |active| {
        rig.saved_view(|view| {
            view.active_tab() == Some(active)
                && view.host_tab(1) == Some(job.id)
                && view.tab_flags().nth(1) == Some((true, true))
        })
    };
    fixture::until("the second window saves both marks", || marked(job.id))?;
    rig.cli(&[
        "send",
        "--submit",
        "main",
        r"printf '\033]9;Foreground\007\033]7501;state=working\007'",
    ])?;
    fixture::until("the foreground report", || {
        Ok(interaction::activity(&rig)?
            .iter()
            .any(|row| row.pane == "main" && row.activity == Activity::Working))
    })?;

    rig.display.focus(first)?;
    fixture::until(
        "the first window keeps both marks on the unopened tab",
        || marked(original.id),
    )?;
    rig.palette("Next host")?;
    ensure!(rig.shell_pid("the local shell")? != other);
    let notices = rig.path("notices");
    ensure!(!notices.exists(), "The second window was in front");

    rig.cli(&[
        "send",
        "--submit",
        &pane,
        r"printf '\033]9;Muted\007\033]7501;state=blocked\007'",
    ])?;
    fixture::until("the muted tab reports a blocked program", || {
        Ok(interaction::activity(&rig)?
            .iter()
            .any(|row| row.pane == pane && row.activity == Activity::Blocked))
    })?;
    rig.cli(&["send", "--submit", "main", r"printf '\033]9;Finished\007'"])?;
    let receipt = fixture::nonempty(&notices, "background alert")?;
    ensure!(check_notice(&receipt)?["body"] == "Finished", "{receipt}");

    rig.display.keys(&["alt+F4"])?;
    fixture::until("first window closed", || {
        Ok(rig.display.windows()?.iter().all(|w| w.id != first))
    })?;
    rig.display.focus(second)?;
    rig.expect_shell(other, "surviving window before activation")?;
    activate_notice(&rig, second, main, "Build machine")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_terminal_notifications_open_the_reporting_pane() -> Result<()> {
    for (request, titled) in [("9", false), ("777;notify;Build", true)] {
        let mut rig = Rig::try_new()?;
        let _services = Services::start(&mut rig)?;
        rig.write_config(
            "return { workspace = {
                program_notifications = true,
                notification_sounds = { notification = false }
            } }",
        )?;

        rig.start_host(None)?;
        let directory = rig.session_dir();
        let (_app, window) = rig.open(&["--host-dir", directory.to_str().unwrap(), "--local"])?;
        let pid = rig.shell_pid("the reporting shell")?;

        rig.display.keys(&["alt+Return"])?;
        ensure!(rig.shell_pid("another pane")? != pid);
        rig.palette("Next host")?;
        ensure!(rig.shell_pid("the local shell")? != pid);
        fixture::until("the reporting pane has no viewer", || {
            Ok(rig.viewers()?.get(&pid) == Some(&0))
        })?;

        rig.cli(&[
            "send",
            "--submit",
            "main",
            &format!(r"printf '\033]{request};a < b & c > d\007'"),
        ])?;

        let receipt = fixture::nonempty(&rig.path("notices"), "a terminal notification")?;
        let notice = check_notice(&receipt)?;
        ensure!(
            notice["title"]
                .as_str()
                .is_some_and(|title| title.ends_with(" · Build") == titled),
            "{notice}"
        );
        ensure!(notice["body"] == "a &lt; b &amp; c &gt; d", "{notice}");
        ensure!(
            notice["silent"] == true && notice["sound"].is_null(),
            "{notice}"
        );

        activate_notice(&rig, window, pid, "Build machine")?;
        assert_eq!(rig.viewers()?.get(&pid), Some(&1));
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_program_notification_opens_the_reporting_pane() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = Services::start(&mut rig)?;
    rig.write_config("return { workspace = { program_notifications = true } }")?;
    rig.start_host(None)?;
    let directory = rig.session_dir();
    let (_app, window) = rig.open(&["--host-dir", directory.to_str().unwrap(), "--local"])?;
    let host = rig.shell_pid("host shell")?;

    rig.palette("Next host")?;
    let local = rig.shell_pid("local shell")?;
    ensure!(local != host);

    let go = rig.path("report");
    rig.cmd(&format!(
        r"while ! test -f {}; do sleep 0.02; done; printf '\033]7501;state=blocked:app=Build:msg=UmVhZHk/\007'",
        fixture::shell_path(&go)
    ))?;

    rig.display.keys(&["alt+t"])?;
    ensure!(rig.shell_pid("another local tab")? != local);
    rig.palette("Previous host")?;
    rig.expect_shell(host, "the host is in front")?;

    fs::write(go, [])?;
    let receipt = fixture::nonempty(&rig.path("notices"), "the local program notification")?;
    let notice: Value = serde_json::from_str(&receipt)?;
    ensure!(
        notice["title"]
            .as_str()
            .is_some_and(|s| s.contains("This computer")),
        "{notice}"
    );
    ensure!(notice["body"] == "Blocked · Ready?", "{notice}");

    rig.palette("Next host")?;
    rig.display.keys(&["alt+p"])?;
    rig.filter_picker(window, "Toggle sidebar")?;
    activate_notice(&rig, window, local, "This computer")
}
