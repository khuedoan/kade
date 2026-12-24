use crate::actions::Command;
use crate::components::{buttons, chrome};
use crate::layout;
use crate::platform::keyboard::{key_modifiers, physical_key};
#[cfg(test)]
use crate::settings;
use crate::settings::Settings;
use crate::theme::readable_accent;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
#[cfg(test)]
use anyhow::Result;
use gpui::prelude::*;
use gpui::{Context, Div, KeyDownEvent, Keystroke, div, px, rgb};
#[cfg(test)]
use kade_config::commands::Builtin;
use kade_config::commands::{Invocation, binding_label};
use kade_config::shortcuts::{self, Engine, SEQUENCE_TIMEOUT};
#[cfg(test)]
use kade_protocol::api::window::SplitDirection;

pub(crate) type Shortcuts = Engine<Command>;
pub(crate) type KeyMatch = shortcuts::KeyMatch<Command>;

#[cfg(test)]
pub(crate) fn configured(options: &str) -> Result<Shortcuts> {
    let (_, keys) = settings::parse_lua(&format!("return {{ shortcuts = {{ {options} }} }}"))?;
    Ok(keys)
}

pub(crate) fn default_command(key: &Keystroke) -> Option<Command> {
    if key.modifiers.function {
        return None;
    }
    Invocation::shortcut(&key.key, key_modifiers(key.modifiers)).map(Command::from)
}

impl Desktop {
    pub(crate) fn match_shortcut(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> KeyMatch {
        let key = &event.keystroke;
        let before = self.input.shortcuts.deadline();
        let mode = self.input.shortcuts.mode();
        let m = key.modifiers;
        let entering_text = self
            .overlay
            .palette
            .as_ref()
            .is_some_and(|palette| !palette.pane_menu() || !(m.alt || m.control || m.platform));

        let result = self.input.shortcuts.key_with_physical(
            &key.key,
            key_modifiers(m),
            physical_key(event),
            entering_text,
        );

        if mode != self.input.shortcuts.mode() {
            cx.notify();
        }

        if before != self.input.shortcuts.deadline() {
            cx.notify();
            if let Some(deadline) = self.input.shortcuts.deadline() {
                let timer = cx.background_executor().timer(SEQUENCE_TIMEOUT);
                Self::on_ready(cx, timer, move |app, (), cx| {
                    if app.input.shortcuts.deadline() == Some(deadline) {
                        app.input.shortcuts.clear();
                        cx.notify();
                    }
                })
                .detach();
            }
        }

        result
    }
}

impl InputState {
    pub(crate) fn shortcut_notice(
        &self,
        settings: &Settings,
        overlay: &Overlay,
        width: i32,
        height: i32,
        os: gpui::OperatingSystem,
    ) -> Option<Div> {
        let title = if let Some(pending) = &self.keyboard.pending_paste {
            if pending.transfer.is_some() {
                return None;
            }

            "Pasting · Esc cancels".to_owned()
        } else if self.shortcuts.waiting() {
            "Waiting for next shortcut key · Esc cancels".to_owned()
        } else {
            let name = self
                .shortcuts
                .mode_name()
                .filter(|_| overlay.palette.is_none())?;
            format!("{name} mode · Esc exits")
        };

        let ui = settings.ui();
        let mut notice = chrome::dialog(ui, ui.surface)
            .absolute()
            .bottom_3()
            .left_3()
            .max_w(px(layout::logical_pixels((width - 24).clamp(1, 460))))
            .px_3()
            .py_2()
            .text_sm()
            .child(div().truncate().child(title));

        if self.keyboard.pending_paste.is_none() {
            let mut hints = self.shortcuts.next_keys(overlay.palette.is_some());
            let rows = usize::try_from((height - 64) / 24)
                .unwrap_or_default()
                .min(8);

            for (keys, action) in hints.by_ref().take(rows) {
                notice = notice.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .text_color(rgb(readable_accent(ui.accent, ui.surface)))
                                .truncate()
                                .child(buttons::shortcut_label(keys, os)),
                        )
                        .child(div().truncate().child(binding_label(action).into_owned())),
                );
            }

            if rows > 0 && hints.next().is_some() {
                notice = notice.child(div().text_color(rgb(ui.muted)).child("…"));
            }
        }

        Some(notice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leader_respects_overrides_and_keeps_single_key_hints() -> Result<()> {
        use kade_config::key::Modifiers;

        let (prefix, modifier) = if cfg!(target_os = "macos") {
            ("cmd+;", Modifiers::PLATFORM)
        } else {
            ("alt+;", Modifiers::ALT)
        };
        let mut keys = configured(&format!(r#"bindings = {{ ["{prefix}>w"] = "pane.find" }}"#))?;
        keys.install_defaults(Command::from)?;
        assert_eq!(keys.hint("window.new"), Builtin::NewTab.keys()[0]);
        for (key, expected) in [
            ("w", Command::Action(Builtin::FindPane)),
            (":", Command::Action(Builtin::OpenCommandPalette)),
            ("?", Command::Action(Builtin::GettingStarted)),
            ("9", Command::MovePaneToIndex(8)),
        ] {
            assert!(matches!(keys.key(";", modifier, false), KeyMatch::Pending));
            assert!(
                matches!(keys.key(key, Modifiers::empty(), false), KeyMatch::Run(actual) if actual == expected)
            );
        }
        for (key, expected) in [
            ("p", Command::Action(Builtin::SwitchSession)),
            ("w", Command::Action(Builtin::PickWorktree)),
            ("a", Command::Action(Builtin::ProjectAgents)),
            ("n", Command::Action(Builtin::NewSession)),
        ] {
            assert!(matches!(keys.key(";", modifier, false), KeyMatch::Pending));
            assert!(matches!(
                keys.key("p", Modifiers::empty(), false),
                KeyMatch::Pending
            ));
            assert!(
                matches!(keys.key(key,Modifiers::empty(),false),KeyMatch::Run(actual) if actual == expected)
            );
        }
        let mut disabled = configured(&format!(r#"bindings = {{ ["{prefix}"] = false }}"#))?;
        disabled.install_defaults(Command::from)?;
        assert!(matches!(
            disabled.key(";", modifier, false),
            KeyMatch::Unbound
        ));
        assert!(!disabled.waiting());
        Ok(())
    }

    #[test]
    fn each_default_chord_dispatches_its_exact_command() {
        let os = if cfg!(target_os = "macos") {
            gpui::OperatingSystem::Mac
        } else {
            gpui::OperatingSystem::Linux
        };

        for &action in Builtin::ALL {
            for hint in action.keys() {
                let binding = shortcuts::key_name(hint).replace('+', "-");
                let key = Keystroke::parse_with_os(&binding, os).expect("valid default shortcut");
                assert!(
                    default_command(&key) == Some(Command::from(action)),
                    "{hint} must dispatch {action:?}",
                );
            }
        }
    }

    #[test]
    fn number_shortcuts_select_the_matching_tab_without_stealing_zero() {
        for index in 0..9 {
            let mut key = Keystroke::parse("alt-1").unwrap();
            key.key = (index + 1).to_string();
            let expected = Some(Command::JumpToTab(index));
            if cfg!(target_os = "macos") {
                assert!(default_command(&key).is_none(), "Option {}", key.key);
                key.modifiers = gpui::Modifiers::command();
            }
            assert!(default_command(&key) == expected, "{key:?}");
        }

        let zero = Keystroke::parse("alt-0").unwrap();
        assert!(default_command(&zero).is_none());
    }

    #[test]
    fn alt_enter_splits_the_focused_pane_by_best_fit() {
        let split = Keystroke::parse("alt-enter").unwrap();
        assert!(matches!(
            default_command(&split),
            Some(Command::Action(Builtin::Split(SplitDirection::BestFit)))
        ));

        let enter = Keystroke::parse("enter").unwrap();
        assert!(default_command(&enter).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_tab_shortcuts_accept_native_shifted_keys_and_overrides() -> Result<()> {
        let mut shortcuts =
            configured(r#"bindings = { ["cmd+shift+["] = "palette.open", ["cmd+}"] = false }"#)?;
        let mut resolve = |key: &'static str| {
            let event = Keystroke::parse(key).unwrap();
            shortcuts.key(&event.key, key_modifiers(event.modifiers), false)
        };

        assert!(matches!(
            resolve("cmd-{"),
            KeyMatch::Run(Command::Action(Builtin::OpenCommandPalette))
        ));
        assert!(matches!(resolve("cmd-}"), KeyMatch::Unbound));

        Ok(())
    }

    #[test]
    fn invalid_shortcuts_are_rejected() {
        assert!(configured(r#"bindings = { ["alt+r"] = "Missing command" }"#).is_err());
        assert!(configured("bindings = {}, unknown = true").is_err());
    }

    #[test]
    fn a_nested_mode_returns_to_its_parent_after_one_complete_shortcut() -> Result<()> {
        let mut shortcuts = configured(
            r#"bindings = { ["alt+r"] = "mode.enter resize" },
            modes = {
                resize = { bindings = { p = "mode.enter panels", left = "pane.resize shrink" } },
                panels = { once = true, exclusive = false, bindings = {
                    ["g > p"] = "palette.open"
                }}
            }"#,
        )?;

        let key = |shortcuts: &mut Shortcuts, name| {
            let key = Keystroke::parse(name).unwrap();
            shortcuts.key(&key.key, key_modifiers(key.modifiers), false)
        };

        assert!(matches!(key(&mut shortcuts, "alt-r"), KeyMatch::Pending));
        assert_eq!(shortcuts.mode_name(), Some("resize"));

        assert!(matches!(key(&mut shortcuts, "p"), KeyMatch::Pending));
        assert!(matches!(key(&mut shortcuts, "left"), KeyMatch::Run(_)));
        assert_eq!(shortcuts.mode_name(), Some("panels"));

        assert!(matches!(key(&mut shortcuts, "g"), KeyMatch::Pending));
        assert_eq!(shortcuts.mode_name(), Some("panels"));
        assert!(matches!(
            key(&mut shortcuts, "p"),
            KeyMatch::Run(Command::Action(Builtin::OpenCommandPalette))
        ));
        assert_eq!(shortcuts.mode_name(), Some("resize"));

        assert!(matches!(key(&mut shortcuts, "escape"), KeyMatch::Pending));
        assert_eq!(shortcuts.mode_name(), None);

        Ok(())
    }
}
