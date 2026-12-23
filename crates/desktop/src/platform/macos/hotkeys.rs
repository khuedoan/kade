use super::Activate;
use anyhow::{Context as _, Result, ensure};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::{App, Global};
use kade_config::Workspace;
use kade_config::commands::Builtin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trigger {
    Visibility,
    QuickTerminal,
}

type Bindings = Vec<(HotKey, Trigger)>;

fn parse(settings: &Workspace) -> Result<Bindings> {
    let mut bindings = Vec::new();
    for (trigger, value) in [
        (Trigger::Visibility, &settings.toggle_visibility_shortcut),
        (Trigger::QuickTerminal, &settings.quick_terminal_shortcut),
    ] {
        if let Some(value) = value {
            let key = value.parse().context("Invalid global keyboard shortcut")?;
            ensure!(
                !bindings.iter().any(|&(registered, _)| registered == key),
                "Choose different global shortcuts for visibility and quick terminal"
            );
            bindings.push((key, trigger));
        }
    }
    Ok(bindings)
}

pub(crate) fn check_hotkeys(settings: &Workspace) -> Result<()> {
    parse(settings).map(drop)
}

#[derive(Default)]
struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    bindings: Bindings,
}

impl Global for Hotkeys {}
