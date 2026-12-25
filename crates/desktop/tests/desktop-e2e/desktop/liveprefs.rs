use super::Rig;
use crate::fixture::{self, Process, WAIT};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_settings_applies_font_to_the_existing_shell() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config("return { terminal = { font_size = 14 } }")?;
    let (app, workspace) = open_local(&rig)?;
    let initial = rig.fitted_shell("the original terminal grid")?;
    assert_eq!(saved_font_size(&rig)?, json!(14.0));

    let display = &rig.display;
    display.keys(&["alt+,"])?;
    let settings = native_window(&rig, &app, "Settings")?;
    display.focus(settings)?;
    rig.accessible(&["Font", "press"])?;
    rig.accessible(&["Increase font size", "press"])?;
    rig.accessible(&["Discard draft"])?;
    rig.accessible(&["Close Settings", "press"])?;
    rig.accessible(&["Save or discard your draft before you close this window."])?;
    assert_eq!(saved_font_size(&rig)?, json!(14.0));
    assert_eq!(rig.pty_size(initial.pid)?, initial.size);

    rig.accessible(&["Discard draft", "press"])?;
    rig.accessible(&["Reload saved", "without", "Reset font"])?;
    rig.accessible(&["Increase font size", "press"])?;
    rig.accessible(&["Reset font"])?;
    rig.screenshot(Some(settings), "live-settings-font.png")?;
    rig.accessible(&["Save", "press"])?;
    fixture::until("the settings save a 15 pt font", || {
        Ok(saved_font_size(&rig)? == json!(15.0))
    })?;

    rig.accessible(&["Close Settings", "press"])?;
    closed_window(&rig, settings)?;
    display.focus(workspace)?;
    fixture::until("the original PTY uses the larger font", || {
        let size = rig.pty_size(initial.pid)?;
        Ok(size.rows < initial.size.rows && size.columns < initial.size.columns)
    })?;
    rig.expect_shell(initial.pid, "the original shell accepts input after Save")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_diagnostics_copies_a_redacted_live_report() -> Result<()> {
    const PRIVATE_TEXT: &str = "PRIVATE-TERMINAL-TEXT-417";
    const OLD_CLIPBOARD: &str = "clipboard before diagnostics";

    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (app, workspace) = open_local(&rig)?;
    let shell = rig.shell_pid("the diagnostics source shell")?;
    rig.cmd(&format!(
        r"printf '\033[2J\033[H\033[48;2;19;145;233m{PRIVATE_TEXT}\033[0m\r\n'"
    ))?;
    fixture::until("the terminal shows the private text", || {
        rig.has_color(workspace, [19, 145, 233], 500)
    })?;

    rig.display.write_clipboard(OLD_CLIPBOARD)?;
    rig.display.expect_clipboard(OLD_CLIPBOARD)?;
    rig.palette("Open diagnostics")?;
    let diagnostics = native_window(&rig, &app, "Diagnostics")?;
    let display = &rig.display;
    display.focus(diagnostics)?;
    for section in ["Connection", "Sync", "Graphics"] {
        rig.accessible(&[section])?;
    }

    rig.accessible(&["Copy redacted report", "press"])?;
    let report = fixture::wait("the copied diagnostics report", WAIT, || {
        Ok(display
            .read_clipboard()
            .ok()
            .filter(|text| !text.is_empty() && text != OLD_CLIPBOARD))
    })?;

    let home = rig.path("");
    let home = home.to_str().context("Invalid test home path")?;
    ensure!(
        !report.contains(PRIVATE_TEXT),
        "Report includes terminal text"
    );
    ensure!(!report.contains(home), "Report includes the home path");
    check_summary(&report)?;

    rig.screenshot(Some(diagnostics), "live-diagnostics.png")?;
    rig.cli(&["api", "request", r#"{"op":"server.status"}"#])?;
    for (page, label, button, header, expected, image) in [
        (
            "Requests",
            "server.status",
            "Copy requests",
            "Kade request log",
            "server.status\tSucceeded",
            "live-requests.png",
        ),
        (
            "Network",
            "Connected",
            "Copy network history",
            "Kade connection history",
            "Connected\tLocal socket",
            "live-network.png",
        ),
    ] {
        rig.accessible(&[page, "press"])?;
        rig.accessible(&[label])?;
        rig.accessible(&[button, "press"])?;
        let copy = fixture::wait(
            "the selected diagnostics page on the clipboard",
            WAIT,
            || {
                Ok(display
                    .read_clipboard()
                    .ok()
                    .filter(|text| text.starts_with(header)))
            },
        )?;
        ensure!(
            copy.contains(expected),
            "Missing {expected} on the {page} page"
        );
        ensure!(
            !copy.contains(home) && !copy.contains(PRIVATE_TEXT),
            "Private data on the {page} page"
        );
        rig.screenshot(Some(diagnostics), image)?;
    }
    display.keys(&["Escape"])?;
    closed_window(&rig, diagnostics)?;
    display.focus(workspace)?;
    rig.expect_shell(
        shell,
        "the original shell accepts input after diagnostics closes",
    )
}

fn check_summary(report: &str) -> Result<()> {
    let mut lines = report.lines();
    assert_eq!(lines.next(), Some("Kade diagnostics"));
    let mut facts = BTreeMap::new();
    for line in lines {
        let (name, value) = line.split_once(": ").context("Invalid diagnostics row")?;
        ensure!(!value.is_empty(), "Empty diagnostics row {name}");
        ensure!(facts.insert(name, value).is_none(), "Duplicate row {name}");
    }

    for (name, expected) in [
        ("Host status", "Online"),
        ("Connection path", "Local socket"),
        ("Workspace view", "Current"),
        ("Tabs with pending edits", "0"),
        ("Focused terminal", "Live"),
        ("Display scale", "1×"),
    ] {
        assert_eq!(facts.remove(name), Some(expected), "{name}");
    }
    assert_eq!(
        facts.into_keys().collect::<Vec<_>>(),
        ["Program activity", "Renderer", "Software emulation"]
    );
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_updates_saves_a_channel_without_an_installation() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (app, workspace) = open_local(&rig)?;
    let shell = rig.shell_pid("the shell before opening updates")?;
    rig.palette("Check for updates")?;
    let updates = native_window(&rig, &app, "Kade Updates")?;
    let display = &rig.display;
    display.focus(updates)?;

    rig.accessible(&["Preview", "press"])?;
    let saved = fixture::nonempty(
        &rig.path("config/kade/desktop-updates/preferences.json"),
        "the selected update channel",
    )?;
    assert_eq!(
        serde_json::from_str::<Value>(&saved)?,
        json!({"channel": "preview", "daily": false})
    );
    rig.screenshot(Some(updates), "live-updates-preview.png")?;

    rig.accessible(&["Close Updates", "press"])?;
    closed_window(&rig, updates)?;
    display.focus(workspace)?;
    rig.expect_shell(
        shell,
        "the original shell accepts input after updates close",
    )
}

fn open_local(rig: &Rig) -> Result<(Process, u64)> {
    rig.open_command(
        rig.display
            .cmd(fixture::bin("kade-desktop")?)
            .arg("--local")
            .env_remove("KADE_UPDATE_INSTALLATION")
            .env_remove("KADE_UPDATE_CATALOG"),
    )
}

fn native_window(rig: &Rig, process: &Process, title: &str) -> Result<u64> {
    fixture::wait(&format!("the native {title} window"), WAIT, || {
        let windows = rig.display.windows()?;
        let mut matches = windows.iter().filter(|window| {
            window.pid == Some(process.0.id()) && window.name.as_deref() == Some(title)
        });
        let window = matches.next().map(|window| window.id);
        ensure!(matches.next().is_none(), "Multiple {title} windows");
        Ok(window)
    })
}

fn closed_window(rig: &Rig, id: u64) -> Result<()> {
    fixture::until("the native window closes", || {
        Ok(!rig.display.windows()?.iter().any(|window| window.id == id))
    })
}

fn saved_font_size(rig: &Rig) -> Result<Value> {
    let config = fixture::text(
        rig.display
            .cmd(fixture::bin("kade-desktop")?)
            .args(["config", "show"]),
    )?;
    let config: Value = serde_json::from_str(&config)?;
    config
        .pointer("/terminal/font_size")
        .cloned()
        .context("Missing saved font size")
}
