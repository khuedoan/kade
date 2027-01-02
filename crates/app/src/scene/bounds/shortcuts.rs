//! Deliver the same positions under different layouts to a focused workspace.

use super::{Builtin, REFRESH, Workspace};
use gpui::NativeKeyCode::{Evdev, Mac};
use gpui::{KeyDownEvent, Keystroke, NativeKeyCode, PhysicalKey, PlatformInput, TestAppContext};
use kade_protocol::terminal::{Input, Intent};

pub(super) fn press(key: &'static str, code: NativeKeyCode) -> KeyDownEvent {
    let keystroke = Keystroke::parse(key).expect("logical key");
    KeyDownEvent {
        physical_key: Some(PhysicalKey {
            code,
            modifiers: keystroke.modifiers,
        }),
        keystroke,
        is_held: false,
        prefer_character_input: false,
    }
}

pub(super) fn send(desk: &mut Workspace, event: KeyDownEvent) {
    desk.cx
        .update(|window, cx| window.dispatch_event(PlatformInput::KeyDown(event), cx));
    desk.refresh(REFRESH);
}

#[gpui::test]
fn positions_follow_the_keyboard_and_logical_bindings_follow_the_layout(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = { bindings = {
        ["ctrl+physical:16"] = "window.new",
        ["ctrl+q"] = "palette.open",
    } } }"#,
    );

    let qwerty_q = [Evdev(16), Mac(0x0c)];
    let azerty_q = [Evdev(30), Mac(0x00)];
    for (position, moved) in qwerty_q.into_iter().zip(azerty_q) {
        let before = desk.state().tabs;
        send(&mut desk, press("ctrl-q", position));
        send(&mut desk, press("ctrl-a", position));
        assert_eq!(desk.state().tabs, before + 2, "position {position:?}");

        send(&mut desk, press("ctrl-q", moved));
        assert_eq!(desk.state().tabs, before + 2, "moved Q on {moved:?}");
        desk.cx
            .update(|_, cx| assert!(desk.driver.desktop.read(cx).overlay.palette.is_some()));
        desk.cx.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn only_a_known_position_can_disable_a_logical_action(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = { bindings = {
            ["ctrl+physical:16"] = false,
            ["ctrl+q"] = "window.new",
        } } }"#,
    );
    send(&mut desk, press("ctrl-q", Mac(0x0c)));
    assert_eq!(
        desk.state().tabs,
        1,
        "an explicit unbinding blocks the logical action"
    );

    for code in [Evdev(0), Mac(0xff)] {
        let before = desk.state().tabs;
        send(&mut desk, press("ctrl-q", code));
        assert_eq!(desk.state().tabs, before + 1, "unknown position {code:?}");
    }
    let before = desk.state().tabs;
    desk.cx.simulate_keystrokes("ctrl-q");
    assert_eq!(
        desk.state().tabs,
        before + 1,
        "a logical event cannot reuse a previous position"
    );
}

#[gpui::test]
fn a_keypad_can_complete_a_sequence_without_using_main_return(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = { bindings = {
        ["ctrl+g > physical:96"] = "window.new",
    } } }"#,
    );
    for (main, keypad) in [(Evdev(28), Evdev(96)), (Mac(0x24), Mac(0x4c))] {
        let before = desk.state().tabs;
        desk.cx.simulate_keystrokes("ctrl-g");
        send(&mut desk, press("enter", main));
        assert_eq!(desk.state().tabs, before);
        desk.cx.simulate_keystrokes("ctrl-g");
        send(&mut desk, press("enter", keypad));
        assert_eq!(desk.state().tabs, before + 1);
    }
}

#[gpui::test]
fn character_input_and_uncommitted_text_take_priority_over_positions(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = { bindings = {
        ["ctrl+alt+physical:16"] = "window.new",
        ["ctrl+physical:16"] = "window.new",
    } } }"#,
    );
    let shell = desk.state().focus.unwrap();
    desk.cx.update(|window, _| window.activate_window());
    desk.refresh(REFRESH);

    let mut alt_gr = press("ctrl-alt-q", Evdev(16));
    alt_gr.keystroke.key_char = Some("@".to_owned());
    alt_gr.prefer_character_input = true;
    send(&mut desk, alt_gr);
    let writes = super::keyboard::terminal_writes(&mut desk, shell);
    assert!(
        matches!(writes.as_slice(), [Input::Intent(view)] if matches!(&view.intent, Intent::Text(commit) if commit == "@"))
    );

    desk.cx
        .update(|window, cx| desk.driver.mark_text(shell, "kan", window, cx));
    desk.refresh(REFRESH);
    send(&mut desk, press("ctrl-q", Mac(0x0c)));
    assert_eq!(desk.state().tabs, 1);
    desk.cx.update(|_, cx| {
        assert!(
            desk.driver
                .desktop
                .read(cx)
                .input
                .composition(shell)
                .is_some(),
            "the original pane still owns the preedit"
        );
    });
}

#[gpui::test]
fn physical_keys_cannot_bypass_a_modal_view_or_a_higher_layer(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = {
        bindings = {
            ["ctrl+physical:16"] = "window.new",
            ["ctrl+g"] = "mode.enter once",
        },
        modes = { once = { once = true, bindings = { ["ctrl+q"] = "palette.open" } } },
    } }"#,
    );
    desk.act(Builtin::TabOverview);
    send(&mut desk, press("ctrl-q", Mac(0x0c)));
    assert!(desk.state().overview);
    desk.cx.simulate_keystrokes("escape ctrl-g");
    send(&mut desk, press("ctrl-q", Mac(0x0c)));
    assert_eq!(desk.state().tabs, 1);
    desk.cx
        .update(|_, cx| assert!(desk.driver.desktop.read(cx).overlay.palette.is_some()));
    desk.cx.simulate_keystrokes("escape");
    send(&mut desk, press("ctrl-q", Mac(0x0c)));
    assert_eq!(desk.state().tabs, 2);
}

#[cfg(target_os = "macos")]
mod option {
    use super::{Mac, PlatformInput, TestAppContext, Workspace, press, send};
    use crate::scene::bounds::keyboard::terminal_writes;
    use gpui::KeyUpEvent;
    use kade_protocol::terminal::{GridSize, Input};
    use kade_terminal::{CellSize, Engine};

    fn stroke(desk: &mut Workspace, chord: &'static str, code: u16, text: &str) {
        let mut event = press(chord, Mac(code));
        event.keystroke.key_char = (!text.is_empty()).then(|| text.to_owned());
        let release = KeyUpEvent {
            keystroke: event.keystroke.clone(),
        };
        send(desk, event);
        desk.cx.update(|window, cx| {
            window.dispatch_event(PlatformInput::KeyUp(release), cx);
        });
    }

    fn shell_bytes(desk: &mut Workspace, chord: &'static str, code: u16, text: &str) -> Vec<u8> {
        let host =
            Engine::try_new(GridSize::INITIAL, CellSize::default()).expect("terminal engine");
        let shell = desk.state().focus.expect("focused terminal");
        stroke(desk, chord, code, text);
        let mut bytes = Vec::new();
        for input in terminal_writes(desk, shell) {
            let Input::Intent(view) = input else {
                panic!("expected a terminal key");
            };
            println!(
                "OPTION-ROUTE {chord} {}",
                serde_json::to_string(&view.intent).expect("serialize terminal input")
            );
            bytes.extend(
                host.admit(view.intent)
                    .expect("encode key")
                    .expect("terminal key bytes"),
            );
        }
        bytes
    }

    #[gpui::test]
    fn default_shortcuts_leave_layout_text_to_the_shell(cx: &mut TestAppContext) {
        let mut desk = Workspace::open(cx);
        for (layout, chord, code, text) in [
            ("German", "alt-5", 0x17, "["),
            ("German", "alt-6", 0x16, "]"),
            ("German", "alt-7", 0x1a, "|"),
            ("German", "alt-8", 0x1c, "{"),
            ("German", "alt-9", 0x19, "}"),
            ("German", "alt-l", 0x25, "@"),
            ("British", "alt-3", 0x14, "#"),
        ] {
            assert_eq!(
                shell_bytes(&mut desk, chord, code, text),
                text.as_bytes(),
                "{layout} {chord}"
            );
        }

        let dead_key = press("alt-u", Mac(0x20));
        let result = desk
            .cx
            .update(|window, cx| window.dispatch_event(PlatformInput::KeyDown(dead_key), cx));
        assert!(result.propagate, "the input method needs the dead key");
    }

    #[gpui::test]
    fn alt_word_keys_reach_the_shell_with_the_default_keymap(cx: &mut TestAppContext) {
        let mut desk = Workspace::with_settings(cx, r#"return {terminal = {option_key = "alt"}}"#);
        for (chord, code, text, expected) in [
            ("alt-b", 0x0b, "∫", b"\x1bb"),
            ("alt-f", 0x03, "ƒ", b"\x1bf"),
            ("alt-left", 0x7b, "", b"\x1bb"),
            ("alt-right", 0x7c, "", b"\x1bf"),
        ] {
            assert_eq!(
                shell_bytes(&mut desk, chord, code, text),
                expected,
                "{chord}"
            );
        }
    }

    #[gpui::test]
    fn explicit_option_shortcuts_still_override_layout_text(cx: &mut TestAppContext) {
        let mut desk = Workspace::with_settings(
            cx,
            r#"return { shortcuts = { bindings = {
                ["alt+5"] = "window.new",
                ["alt+physical:4"] = "window.new",
                ["alt+left"] = "window.new",
            } } }"#,
        );
        for (chord, code, text) in [
            ("alt-5", 0x17, "["),
            ("alt-3", 0x14, "#"),
            ("alt-left", 0x7b, ""),
        ] {
            let before = desk.state().tabs;
            stroke(&mut desk, chord, code, text);
            assert_eq!(desk.state().tabs, before + 1, "{chord}");
        }
    }
}

#[gpui::test]
fn shortcut_hints_follow_the_desktop_and_preserve_the_bound_sequence(cx: &mut TestAppContext) {
    use super::accessible_nodes;
    use gpui::{OperatingSystem, PlatformInfo, PlatformTarget};

    for (os, expected) in [
        (OperatingSystem::Mac, ["⌃B → T", "⌥; → P → N", "⇧⌘←"]),
        (
            OperatingSystem::Linux,
            ["Ctrl+B → T", "Alt+; → P → N", "Super+Shift+Left"],
        ),
    ] {
        cx.platform().set_platform_info(PlatformInfo {
            os,
            target: PlatformTarget::Native,
        });
        let mut desk = Workspace::with_settings(
            cx,
            r#"return { shortcuts = { bindings = {
                ["ctrl+b > t"] = "window.new",
                ["alt+;>p>n"] = "pane.split right",
                ["super+shift+left"] = "pane.split down",
            } } }"#,
        );
        desk.cx.simulate_accessibility_activation();
        desk.act(Builtin::OpenCommandPalette);
        let tree = accessible_nodes(&mut desk, true);
        let nodes = tree["nodes"].as_object().unwrap();
        let labels = ["New tab", "Split pane right", "Split pane down"];
        for (label, hint) in labels.into_iter().zip(expected) {
            let controls: Vec<_> = nodes
                .values()
                .map(|node| &node["aria"])
                .filter(|aria| aria["label"] == label)
                .collect();
            assert!(!controls.is_empty(), "missing {label} on {os:?}");
            for control in &controls {
                assert_eq!(control["description"], hint, "{label} on {os:?}");
            }
            if label == "New tab" {
                assert_eq!(controls.len(), 2, "toolbar and palette");
                assert!(
                    controls
                        .iter()
                        .any(|aria| aria["keyboard_shortcut"] == "ctrl+b > t")
                );
            }
        }

        desk.cx.simulate_keystrokes("escape ctrl-b t");
        assert_eq!(desk.state().tabs, 2, "user binding on {os:?}");
    }
}
