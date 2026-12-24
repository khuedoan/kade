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

impl Hotkeys {
    fn trigger(&self, id: u32) -> Option<Trigger> {
        self.bindings
            .iter()
            .find_map(|(key, trigger)| (key.id() == id).then_some(*trigger))
    }

    fn replace(&mut self, next: Bindings) -> Result<()> {
        if next == self.bindings {
            return Ok(());
        }
        if next.is_empty() {
            *self = Self::default();
            return Ok(());
        }

        let manager = match self.manager.as_ref() {
            Some(manager) => manager,
            None => self.manager.insert(GlobalHotKeyManager::new()?),
        };
        let mut added = Vec::new();
        for &(key, _) in &next {
            if !self.bindings.iter().any(|&(other, _)| other == key) {
                if let Err(error) = manager.register(key) {
                    manager.unregister_all(&added)?;
                    return Err(error).context("Cannot register global shortcut");
                }
                added.push(key);
            }
        }
        for &(key, _) in &self.bindings {
            if !next.iter().any(|&(other, _)| other == key) {
                manager.unregister(key)?;
            }
        }
        self.bindings = next;
        Ok(())
    }
}

pub(super) fn apply(settings: &Workspace, cx: &mut App) -> Result<()> {
    cx.global_mut::<Hotkeys>().replace(parse(settings)?)
}

pub(super) fn install(cx: &mut App) {
    cx.set_global(Hotkeys::default());
    let (send, receive) = async_channel::bounded(8);
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed && send.try_send(event.id).is_err() {
            tracing::warn!("Cannot deliver global shortcut");
        }
    }));
    cx.spawn(async move |cx| {
        while let Ok(id) = receive.recv().await {
            cx.update(|cx| match cx.global::<Hotkeys>().trigger(id) {
                Some(Trigger::Visibility) => super::toggle_visibility(cx),
                Some(Trigger::QuickTerminal) => Activate(Some(Builtin::QuickTerminal)).run(cx),
                None => {}
            });
        }
    })
    .detach();
}
