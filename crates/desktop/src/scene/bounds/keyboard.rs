//! A UI key can change focus before its release reaches the window.

use super::{Builtin, HostEvent, REFRESH, TerminalEvent, Workspace};
use crate::actions::{Command, CommandSearch, HostTask, Page, Palette};
use crate::blocks::terminal;
use crate::hosts::preferences::test_host;
use crate::scene::PALETTE_KEY;
use crate::session::{Event, KEY_EVENT_CAPACITY};
use gpui::{
    KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput, TestAppContext, point, px, rgb, size,
};
use kade_client::PaneId;
use kade_config::commands::Direction;
use kade_protocol::terminal::{Input, Intent, KeyAction};
use kade_terminal::Paste;

fn key(desk: &mut Workspace, name: &'static str, action: KeyAction) {
    let mut keystroke = Keystroke::parse(name).expect("key");
    // XKB supplies the text of a printable key on both press and release.
    // A physical key without text can still be waiting for composition.
    keystroke.key_char = terminal::single_char(name).map(|ch| ch.to_string());

    let input = match action {
        KeyAction::Release => PlatformInput::KeyUp(KeyUpEvent { keystroke }),
        KeyAction::Press | KeyAction::Repeat => PlatformInput::KeyDown(KeyDownEvent {
            keystroke,
            physical_key: None,
            is_held: action == KeyAction::Repeat,
            prefer_character_input: false,
        }),
    };
    desk.cx
        .update(|window, cx| window.dispatch_event(input, cx));
}

pub(super) fn terminal_writes(desk: &mut Workspace, pane: PaneId) -> Vec<Input> {
    desk.cx.update(|_, cx| {
        desk.driver
            .drain(pane, cx)
            .expect("terminal input")
            .into_iter()
            .filter(|input| matches!(input, Input::UserBytes(_) | Input::Intent(_)))
            .collect()
    })
}

fn create_session(desk: &mut Workspace) -> Event {
    use kade_protocol::api::session::SessionView;

    let request = desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            app.workspace
                .create_session(&mut app.input, Some("Release".into()), None)
                .expect("start session creation");
            app.workspace
                .catalog()
                .pending_session()
                .expect("submitted session edit")
                .clone()
        })
    });
    let session = SessionView {
        id: request.id(),
        name: "Release".into(),
    };
    Event::SessionSaved {
        request,
        result: Ok(session),
    }
}

fn open_session(desk: &mut Workspace, saved: Event) -> PaneId {
    desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .update(cx, |app, cx| app.update_event(saved, cx));
    });
    let pane = desk.state().focus.expect("new session must open a shell");
    desk.reply(pane, HostEvent::Ready);
    pane
}

fn assert_input_paused(desk: &mut Workspace, shell: PaneId) {
    key(desk, "enter", KeyAction::Press);
    assert!(
        terminal_writes(desk, shell).is_empty(),
        "a paused shell received input"
    );
    key(desk, "escape", KeyAction::Press);
    key(desk, "y", KeyAction::Press);
    let writes = terminal_writes(desk, shell);
    assert!(
        matches!(writes.as_slice(), [input] if input.key_event().is_some_and(|key| key.key == "y")),
        "only the first key after Escape should reach the shell"
    );
}

#[gpui::test]
fn a_lost_close_reply_cannot_send_a_command_suffix(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.unwrap();
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            app.workspace
                .hold_tab_close_input(&mut app.input, &[app.workspace.tabs().active()]);
        });
    });

    key(&mut desk, "x", KeyAction::Press);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
        });
    });

    assert_input_paused(&mut desk, shell);
}

#[gpui::test]
fn a_tab_that_moves_to_another_session_cannot_receive_held_input(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().focus.unwrap();
    desk.act(Builtin::NewTab);
    let closing = desk.state().focus.unwrap();
    desk.reply(closing, HostEvent::Ready);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            assert!(app.workspace.panes()[&first].process.is_some());
            app.workspace
                .hold_tab_close_input(&mut app.input, &[app.workspace.tabs().active()]);
            assert!(
                app.input
                    .keyboard
                    .closing
                    .as_ref()
                    .unwrap()
                    .destination
                    .is_some()
            );
        });
    });
    key(&mut desk, "x", KeyAction::Press);
    assert!(terminal_writes(&mut desk, closing).is_empty());

    desk.group_main();
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.prune_pane(closing, cx);
        });
    });
    assert_eq!(desk.state().focus, Some(first));
    assert_input_paused(&mut desk, first);
}

#[gpui::test]
fn typing_during_session_creation_belongs_only_to_the_new_shell(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let old = desk.state().focus.unwrap();
    let saved = create_session(&mut desk);
    key(&mut desk, "e", KeyAction::Press);
    key(&mut desk, "e", KeyAction::Release);
    assert!(terminal_writes(&mut desk, old).is_empty());
    let new = open_session(&mut desk, saved);
    assert_ne!(old, new);
    key(&mut desk, "c", KeyAction::Press);
    key(&mut desk, "c", KeyAction::Release);
    assert!(terminal_writes(&mut desk, old).is_empty());
    let writes = terminal_writes(&mut desk, new);
    let keys: Vec<_> = writes
        .iter()
        .map(|input| {
            let key = input.key_event().unwrap();
            (key.key.as_str(), key.action)
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("e", KeyAction::Press),
            ("e", KeyAction::Release),
            ("c", KeyAction::Press),
            ("c", KeyAction::Release)
        ]
    );
}

#[gpui::test]
fn a_burst_of_complete_keystrokes_reaches_the_original_shell_in_order(cx: &mut TestAppContext) {
    for starting in [false, true] {
        let mut desk = Workspace::open(cx);
        let old = desk.state().focus.unwrap();
        assert!(terminal_writes(&mut desk, old).is_empty());
        let launch = starting.then(|| create_session(&mut desk));
        let line = ["a", "b", "c"]
            .into_iter()
            .cycle()
            .take(255)
            .chain(["enter"]);
        for name in line.clone() {
            key(&mut desk, name, KeyAction::Press);
            key(&mut desk, name, KeyAction::Release);
        }
        let pane = launch.map_or(old, |saved| {
            assert!(terminal_writes(&mut desk, old).is_empty());
            open_session(&mut desk, saved)
        });
        let writes = terminal_writes(&mut desk, pane);
        let actual = writes.iter().map(|input| {
            let event = input.key_event().unwrap();
            (event.key.as_str(), event.action)
        });
        let expected = line.flat_map(|name| [(name, KeyAction::Press), (name, KeyAction::Release)]);
        assert_eq!(writes.len(), 512, "session pending at input = {starting}");
        assert!(actual.eq(expected));
    }
}

#[gpui::test]
fn a_new_shell_must_not_receive_the_suffix_of_an_overflowed_command(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let old = desk.state().focus.unwrap();
    let saved = create_session(&mut desk);
    for _ in 0..=KEY_EVENT_CAPACITY / 2 {
        key(&mut desk, "a", KeyAction::Press);
        key(&mut desk, "a", KeyAction::Release);
    }
    let new = open_session(&mut desk, saved);
    key(&mut desk, "x", KeyAction::Press);
    key(&mut desk, "enter", KeyAction::Press);
    assert!(terminal_writes(&mut desk, old).is_empty());
    assert!(terminal_writes(&mut desk, new).is_empty());

    key(&mut desk, "escape", KeyAction::Press);
    key(&mut desk, "b", KeyAction::Press);
    let writes = terminal_writes(&mut desk, new);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].key_event().unwrap().key, "b");
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn only_plain_option_arrows_repeat_and_release_the_word_key(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.unwrap();
    for (chord, expected) in [
        ("alt-left", "b"),
        ("alt-right", "f"),
        ("alt-shift-left", "left"),
    ] {
        let actions = [KeyAction::Press, KeyAction::Repeat, KeyAction::Release];
        for action in actions {
            key(&mut desk, chord, action);
        }
        let writes = terminal_writes(&mut desk, pane);
        assert_eq!(writes.len(), actions.len(), "{chord}");
        for (input, action) in writes.iter().zip(actions) {
            let event = input.key_event().unwrap();
            assert_eq!(event.key, expected, "{chord}");
            assert_eq!(event.action, action, "{chord}");
        }
    }
}

#[gpui::test]
fn a_terminal_key_still_gets_its_release_after_a_picker_opens(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    key(&mut desk, "a", KeyAction::Press);
    key(&mut desk, "a", KeyAction::Repeat);
    desk.act(Builtin::OpenCommandPalette);
    key(&mut desk, "a", KeyAction::Release);

    key(&mut desk, "escape", KeyAction::Press);
    key(&mut desk, "escape", KeyAction::Release);
    desk.cx
        .update(|_, cx| assert!(desk.driver.desktop.read(cx).overlay.palette.is_none()));

    let writes = terminal_writes(&mut desk, pane);
    let actions: Vec<_> = writes
        .iter()
        .map(|input| {
            let event = input
                .key_event()
                .expect("expected structured keyboard input");
            assert_eq!(event.key, "a");
            assert_eq!(event.text.as_deref(), Some("a"));
            assert_eq!(event.unshifted, Some('a'));
            event.action
        })
        .collect();
    assert_eq!(
        actions,
        [KeyAction::Press, KeyAction::Repeat, KeyAction::Release]
    );
}
