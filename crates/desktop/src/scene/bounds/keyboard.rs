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

mod startup;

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

#[gpui::test]
fn tab_picker_tracks_the_shell_selected_by_down(cx: &mut TestAppContext) {
    for down_before_reorder in [true, false] {
        let mut desk = Workspace::open(cx);
        let main = desk.state().tab;
        let mut add_tab = || {
            desk.act(Builtin::NewTab);
            let state = desk.state();
            let pane = state.focus.unwrap();
            desk.reply(pane, HostEvent::Ready);
            (state.tab, pane)
        };
        let (chosen, chosen_pane) = add_tab();
        let (other, other_pane) = add_tab();
        desk.act(Builtin::PreviousTab);
        desk.act(Builtin::PreviousTab);
        assert_eq!(desk.state().tab, main);

        let highlighted = |desk: &mut Workspace, row: f32| {
            desk.cx.update(|window, cx| {
                let ui = desk.driver.desktop.read(cx).settings.ui();
                let x = window.viewport_size().width / 2. + px(100.);
                let sample = point(x, px(34_f32.mul_add(row, 116.))).scale(window.scale_factor());
                window.painted_quads().iter().any(|quad| {
                    quad.background == rgb(ui.selection).into()
                        && quad.bounds.contains(&sample)
                        && quad.content_mask.bounds.contains(&sample)
                })
            })
        };
        desk.act(Builtin::SwitchTab);
        assert!(highlighted(&mut desk, 0.));
        if down_before_reorder {
            key(&mut desk, "down", KeyAction::Press);
            key(&mut desk, "down", KeyAction::Release);
        }
        desk.catalog(|_, snapshot| {
            assert_eq!(snapshot.windows[1].id, chosen);
            assert_eq!(snapshot.windows[2].id, other);
            snapshot.windows.swap(1, 2);
        });
        if !down_before_reorder {
            desk.cx.simulate_keystrokes("down");
            desk.refresh(REFRESH);
        }

        let (row, tab, pane, unselected) = if down_before_reorder {
            (2., chosen, chosen_pane, other_pane)
        } else {
            (1., other, other_pane, chosen_pane)
        };
        assert!(highlighted(&mut desk, row));
        desk.cx.simulate_keystrokes("enter");
        assert_eq!(desk.state().tab, tab);
        assert_eq!(desk.state().focus, Some(pane));
        desk.reply(pane, HostEvent::Ready);

        key(&mut desk, "x", KeyAction::Press);
        assert!(terminal_writes(&mut desk, unselected).is_empty());
        let writes = terminal_writes(&mut desk, pane);
        assert!(
            writes
                .iter()
                .any(|input| input.key_event().is_some_and(|key| key.key == "x"))
        );
    }
}

#[gpui::test]
fn command_search_keeps_the_common_action_first_for_a_prefix(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("n e");
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().unwrap();
        let items = app.palette_items(palette, w, cx);
        assert_eq!(items[0].1, "New tab");
    });
    desk.cx.simulate_keystrokes("enter");
    assert_eq!(desk.state().tabs, 2);
}

#[gpui::test]
fn command_search_ranks_whole_words_before_embedded_text(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"return {actions = {
            ["Sublime"] = function() end,
            ["Pick Lime"] = function() end,
            ["Lime tree"] = function() end,
            ["Lime"] = function() end,
        }}"#,
    );
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("l i m e");
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().unwrap();
        let items = app.palette_items(palette, w, cx);
        let names: Vec<_> = items.iter().map(|(_, label, _)| *label).collect();
        assert_eq!(names, ["Lime", "Lime tree", "Pick Lime", "Sublime"]);
    });
}

#[gpui::test]
fn command_search_moves_by_one_row_or_one_page(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::OpenCommandPalette);
    for (key, row) in [
        ("ctrl-j", 1),
        ("pagedown", 10),
        ("ctrl-k", 9),
        ("pageup", 0),
        ("ctrl-k", 0),
    ] {
        desk.cx.simulate_keystrokes(key);
        desk.cx.update(|w, cx| {
            let app = desk.driver.desktop.read(cx);
            let palette = app.overlay.palette.as_ref().unwrap();
            let items = app.palette_items(palette, w, cx);
            assert_eq!(palette.query.as_str(), "");
            assert_eq!(palette.selected_row(&items), Some(row), "{key}");
        });
    }
    desk.cx.simulate_resize(size(px(480.), px(250.)));
    desk.cx.simulate_keystrokes("pagedown");
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().unwrap();
        assert_eq!(
            palette.selected_row(&app.palette_items(palette, w, cx)),
            Some(3)
        );
    });
}

#[gpui::test]
fn the_first_command_tracks_its_host_across_refreshes(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let host = |id| test_host(id, "fleetlab");
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            app.overlay.open_palette(
                &mut app.workspace,
                &mut app.input,
                Palette {
                    query: "fleetlab".to_owned().into(),
                    page: Page::Commands(CommandSearch {
                        hosts: vec![host(0), host(1)],
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
        });
    });
    for (order, expected) in [([0, 1], Some(0)), ([1, 0], Some(1)), ([1, 2], None)] {
        desk.cx.update(|_, cx| {
            desk.driver.desktop.update(cx, |app, _| {
                let Page::Commands(search) = &mut app.overlay.palette.as_mut().unwrap().page else {
                    unreachable!()
                };
                search.hosts = order.map(host).into();
            });
        });
        desk.refresh(REFRESH);
        desk.cx.update(|w, cx| {
            let app = desk.driver.desktop.read(cx);
            let palette = app.overlay.palette.as_ref().unwrap();
            let items = app.palette_items(palette, w, cx);
            assert_eq!(items.len(), 2);
            assert!(palette.target == Some(Command::OpenSavedHost(host(0).key)));
            assert_eq!(palette.selected_row(&items), expected);
        });
    }
    desk.cx.simulate_keystrokes("enter down");
    desk.cx.update(|_, cx| {
        let picker = desk
            .driver
            .desktop
            .read(cx)
            .overlay
            .palette
            .as_ref()
            .unwrap();
        assert!(picker.target == Some(Command::OpenSavedHost(host(2).key)));
    });
}

#[gpui::test]
fn a_shortcut_sequence_waits_for_the_overlay_to_close(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        r#"
        return { shortcuts = { bindings = {
            ["ctrl+b > p"] = "palette.open",
            p = "window.new",
        } } }
    "#,
    );
    desk.act(Builtin::TabOverview);
    desk.cx.simulate_keystrokes("p");
    assert!(desk.state().overview);
    assert_eq!(desk.state().tabs, 1);

    desk.cx.simulate_keystrokes("escape ctrl-b p p");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let palette = app
            .overlay
            .palette
            .as_ref()
            .expect("custom command opened the palette");
        assert!(matches!(palette.page, Page::Commands(_)));
        assert_eq!(palette.query.as_str(), "p");
    });
    desk.cx.simulate_keystrokes("escape p");
    assert_eq!(desk.state().tabs, 2);
}

#[gpui::test]
fn paste_approval_cannot_cross_a_framing_change(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    let text = "one\x1b[201~\ntwo";
    desk.reply(
        pane,
        HostEvent::Terminal(TerminalEvent::Output(b"\x1b[?2004h".to_vec())),
    );
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.paste_clipboard_text(Paste::Text(text.into()), cx);
            assert!(app.input.keyboard.pending_insert.is_some());
        });
    });
    desk.reply(
        pane,
        HostEvent::Terminal(TerminalEvent::Output(b"\x1b[?2004l".to_vec())),
    );
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.finish_insert_prompt(true, cx);
            assert!(app.input.keyboard.pending_insert.is_some());
        });
    });
    assert!(terminal_writes(&mut desk, pane).is_empty());
    desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .update(cx, |app, cx| app.finish_insert_prompt(true, cx));
    });
    let writes = terminal_writes(&mut desk, pane);
    assert!(matches!(
        writes.as_slice(),
        [Input::Intent(view)] if matches!(&view.intent, Intent::Paste { text: pasted, approved: Some(false) } if pasted == text)
    ));
}

#[gpui::test]
fn an_insertion_prompt_holds_the_key_before_a_default_shortcut(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.paste_clipboard_text(Paste::Text("hold\n".to_owned()), cx);
            assert!(app.input.keyboard.pending_insert.is_some());
        });
    });
    desk.refresh(REFRESH);
    desk.cx.simulate_keystrokes(PALETTE_KEY);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.keyboard.pending_insert.is_some() && app.overlay.palette.is_none());
    });
    desk.cx.simulate_keystrokes("escape");
    desk.cx.simulate_keystrokes(PALETTE_KEY);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.keyboard.pending_insert.is_none() && app.overlay.palette.is_some());
    });
}

#[gpui::test]
fn leaving_copy_find_returns_to_copy_mode_before_the_shell(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::EnterCopyMode);
    desk.cx.simulate_keystrokes("/ a b");
    assert_eq!(desk.state().find.as_deref(), Some("ab"));

    desk.cx.simulate_keystrokes("escape");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.keyboard.copy_mode.is_some() && app.overlay.palette.is_none());
    });
    desk.cx.simulate_keystrokes("escape");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.keyboard.copy_mode.is_none() && !app.ui_has_keyboard());
    });
}

#[gpui::test]
fn a_preedit_blocks_shortcuts_until_the_commit(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    desk.cx.update(|window, _| window.activate_window());
    desk.refresh(REFRESH);
    desk.cx
        .update(|window, cx| desk.driver.mark_text(pane, "kan", window, cx));
    desk.refresh(REFRESH);
    desk.cx.simulate_keystrokes(PALETTE_KEY);

    let text = "漢e\u{301}";
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.overlay.palette.is_none());
            assert!(app.input.composition(pane).is_some());
            app.commit_terminal_text(text, cx);
            assert!(app.input.composition(pane).is_none());
        });
    });

    let writes = terminal_writes(&mut desk, pane);
    assert!(
        matches!(writes.as_slice(), [Input::Intent(view)] if matches!(&view.intent, Intent::Text(commit) if commit == text))
    );
    desk.cx.simulate_keystrokes(PALETTE_KEY);
    desk.cx
        .update(|_, cx| assert!(desk.driver.desktop.read(cx).overlay.palette.is_some()));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn holding_a_default_command_does_not_repeat_it(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    key(&mut desk, "cmd-t", KeyAction::Press);
    key(&mut desk, "cmd-t", KeyAction::Repeat);
    key(&mut desk, "cmd-t", KeyAction::Release);
    assert_eq!(desk.state().tabs, 2);

    key(&mut desk, "cmd-t", KeyAction::Press);
    assert_eq!(desk.state().tabs, 3);
}

#[gpui::test]
fn leader_splits_and_shift_moves_the_focused_shell(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().focus.unwrap();
    let (leader, left, move_left) = if cfg!(target_os = "macos") {
        ("cmd-;", "cmd-h", "cmd-shift-h")
    } else {
        ("alt-;", "alt-h", "alt-shift-h")
    };
    for chord in [leader, "w", "v"] {
        key(&mut desk, chord, KeyAction::Press);
        key(&mut desk, chord, KeyAction::Release);
    }
    let second = desk.state().focus.unwrap();
    assert_ne!(first, second);
    desk.reply(second, HostEvent::Ready);
    key(&mut desk, move_left, KeyAction::Press);
    assert_eq!(desk.state().focus, Some(second));
    key(&mut desk, left, KeyAction::Press);
    assert_eq!(desk.state().focus, Some(second));
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(!app.can_run(&Builtin::Focus(Direction::Left).into(), w));
        assert!(!app.can_run(&Builtin::Move(Direction::Left).into(), w));
        assert!(app.can_run(&Builtin::Focus(Direction::Right).into(), w));
        assert!(app.can_run(&Builtin::Move(Direction::Right).into(), w));
    });
    desk.act(Builtin::Focus(Direction::Right));
    assert_eq!(desk.state().focus, Some(first));
    assert!(terminal_writes(&mut desk, first).is_empty());
}

fn confirm_move(desk: &mut Workspace, pane: PaneId) {
    use kade_protocol::api::window::{SplitAxis, TiledLayout};
    desk.catalog(|app, next| {
        let to = app
            .workspace
            .catalog()
            .move_destination()
            .expect("submitted move");
        let block = app.workspace.panes()[&pane]
            .process
            .expect("pane is attached")
            .block;
        let source = next
            .windows
            .iter_mut()
            .find(|w| w.layout.blocks.contains(&block))
            .expect("source window");
        source.layout = source
            .layout
            .visible(|member| *member != block)
            .expect("source retains another pane");
        source.focus.is_active = false;
        source.focus.focused_block_id = source.layout.blocks[0];
        if let Some(target) = next.windows.iter_mut().find(|w| w.id == to) {
            assert!(
                target.layout.tree.split(0, 1, SplitAxis::Horizontal),
                "place the moved block"
            );
            target.layout.blocks.push(block);
            target.focus.focused_block_id = block;
            target.focus.is_active = true;
        } else {
            let mut target = next.windows[0].clone();
            target.id = to;
            target.layout.tree = TiledLayout::Pane { pane: 0 };
            target.layout.blocks = vec![block];
            target.focus.focused_block_id = block;
            target.focus.is_active = true;
            next.windows.push(target);
        }
    });
}

#[gpui::test]
fn changing_the_font_keeps_the_tab_overview_open(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let font_size = |desk: &mut Workspace| {
        desk.cx.update(|_, cx| {
            desk.driver
                .desktop
                .read(cx)
                .settings
                .terminal_metrics
                .font_size
        })
    };

    desk.act(Builtin::TabOverview);
    assert!(desk.state().overview);
    let before = font_size(&mut desk);
    desk.act(Builtin::IncreaseFontSize);
    assert!(font_size(&mut desk) > before);
    assert!(desk.state().overview);
}

#[gpui::test]
fn palette_scrolls_only_the_focused_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().focus.expect("first pane");
    desk.split();
    let second = desk.state().focus.expect("second pane");
    for pane in [first, second] {
        let output = b"line\r\n".repeat(200);
        desk.reply(pane, HostEvent::Terminal(TerminalEvent::Output(output)));
    }

    let scroll = |desk: &mut Workspace, pane| {
        desk.cx
            .update(|_, cx| desk.driver.scroll_position(pane, cx).expect("scrollback"))
    };
    let first_bottom = scroll(&mut desk, first);
    assert!(first_bottom.0 > 0);
    assert!(scroll(&mut desk, second).0 > 0);

    desk.act(Builtin::OpenCommandPalette);
    desk.cx
        .simulate_keystrokes("s c r o l l space t o space t o p enter");
    desk.refresh(REFRESH);

    assert_eq!(desk.state().focus, Some(second));
    assert_eq!(scroll(&mut desk, first), first_bottom);
    assert_eq!(scroll(&mut desk, second).0, 0);
    key(&mut desk, "x", KeyAction::Press);
    assert!(terminal_writes(&mut desk, first).is_empty());
    assert!(
        terminal_writes(&mut desk, second)
            .iter()
            .any(|input| input.key_event().is_some_and(|key| key.key == "x"))
    );
}

#[gpui::test]
fn deleting_a_move_destination_keeps_the_picker_open(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let target = desk.state().tab;
    desk.split();
    let source = desk.state().focus.unwrap();
    desk.act(Builtin::MovePaneToNewTab);
    confirm_move(&mut desk, source);

    desk.act(Builtin::MovePaneToTab);
    let command = Command::MovePane { source, target };
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.can_run(&command, w));
    });
    desk.catalog(|_, next| next.windows.retain(|window| window.id != target));

    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(!app.can_run(&command, w));
            assert!(!app.try_run(&command, w, cx));
            assert!(matches!(
                app.overlay.palette.as_ref().map(|p| &p.page),
                Some(Page::MovePane(pane)) if *pane == source
            ));
            assert_eq!(app.workspace.focused_pane(), Some(source));
        });
    });
}

#[gpui::test]
fn leader_moves_the_same_shell_to_a_numbered_tab(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let initial = desk.state();
    let first = initial.focus.unwrap();
    desk.split();
    let second = desk.state().focus.unwrap();
    desk.act(Builtin::MovePaneToNewTab);
    confirm_move(&mut desk, second);
    let stale_move = Command::MovePane {
        source: second,
        target: initial.tab,
    };
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(!app.can_run(&Builtin::MovePaneNextTab.into(), w));
        assert!(app.can_run(&Builtin::MovePanePreviousTab.into(), w));
        assert!(app.can_run(&stale_move, w));
    });
    desk.split();
    let moved = desk.state().focus.unwrap();
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(!app.can_run(&stale_move, w));
            assert!(!app.try_run(&stale_move, w, cx));
            assert!(app.overlay.palette.is_some());
            assert!(app.workspace.catalog().move_destination().is_none());
            assert_eq!(app.workspace.focused_pane(), Some(moved));
        });
    });
    desk.act(Builtin::OpenCommandPalette);
    let leader = if cfg!(target_os = "macos") {
        "cmd-;"
    } else {
        "alt-;"
    };
    for chord in [leader, "1"] {
        key(&mut desk, chord, KeyAction::Press);
        key(&mut desk, chord, KeyAction::Release);
    }
    confirm_move(&mut desk, moved);
    assert_eq!(desk.state().focus, Some(moved));
    key(&mut desk, "x", KeyAction::Press);
    key(&mut desk, "x", KeyAction::Release);
    assert!(
        terminal_writes(&mut desk, moved)
            .iter()
            .any(|input| { input.key_event().is_some_and(|key| key.key == "x") })
    );
    assert!(terminal_writes(&mut desk, first).is_empty());
    assert!(terminal_writes(&mut desk, second).is_empty());

    desk.act(Builtin::NextPane);
    assert_eq!(desk.state().focus, Some(first));
    desk.act(Builtin::NextTab);
    assert_eq!(desk.state().focus, Some(second));
}

#[gpui::test]
fn ssh_answers_return_to_the_login_and_escape_cancels_it(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    for cancel in [false, true] {
        let (tx, rx) = async_channel::bounded(1);
        desk.cx.update(|_, cx| {
            desk.driver.desktop.update(cx, |app, _| {
                app.overlay.run_connect_palette(
                    &mut app.workspace,
                    &mut app.input,
                    Some("SSH question".into()),
                );
                app.overlay.palette.as_mut().unwrap().host_task = HostTask::Connecting {
                    _task: gpui::Task::ready(()),
                    question: Some((String::from("atlas").into(), tx)),
                };
            });
        });
        desk.cx.simulate_keystrokes("a b backspace c");
        desk.cx
            .simulate_keystrokes(if cancel { "escape" } else { "enter" });
        if cancel {
            assert!(rx.is_closed());
        } else {
            assert_eq!(rx.try_recv().unwrap(), "ac");
            desk.cx.update(|_, cx| {
                let palette = desk
                    .driver
                    .desktop
                    .read(cx)
                    .overlay
                    .palette
                    .as_ref()
                    .unwrap();
                assert_eq!(palette.query.as_str(), "atlas");
                assert!(!palette.masks_input());
            });
        }
    }
    assert_eq!(terminal_writes(&mut desk, pane).len(), 0);
}
