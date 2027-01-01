use super::Rig;
use crate::fixture::{self, Process, WAIT};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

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
