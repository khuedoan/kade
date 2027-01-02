use super::keyboard::terminal_writes;
use super::{Builtin, REFRESH, Workspace, accessible_nodes};
use crate::actions::{NameEntry, Page};
use crate::components::query_field::probe::input;
use gpui::{Keystroke, Modifiers, TestAppContext};
use kade_protocol::terminal::{Input, KeyAction};

#[gpui::test]
fn mac_control_a_and_e_move_without_replacing_the_line(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    cx.platform().set_platform_info(gpui::PlatformInfo {
        os: gpui::OperatingSystem::Mac,
        target: gpui::PlatformTarget::Native,
    });
    let pane = desk.state().focus.unwrap();
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_keystrokes("a b c ctrl-a x ctrl-e y");
    assert_eq!(desk.state().find.as_deref(), Some("xabcy"));
    desk.cx.simulate_keystrokes("ctrl-shift-a z");
    assert_eq!(desk.state().find.as_deref(), Some("z"));
    desk.cx.simulate_keystrokes("cmd-a q");
    assert_eq!(desk.state().find.as_deref(), Some("q"));
    desk.cx
        .simulate_keystrokes("a b c ctrl-b ctrl-d ctrl-h ctrl-a ctrl-f ctrl-k");
    assert_eq!(desk.state().find.as_deref(), Some("q"));
    assert!(terminal_writes(&mut desk, pane).is_empty());
    desk.cx.simulate_keystrokes("escape ctrl-a ctrl-e");
    let writes = terminal_writes(&mut desk, pane);
    assert_eq!(
        key_events(&writes),
        [
            ("a", KeyAction::Press),
            ("a", KeyAction::Release),
            ("e", KeyAction::Press),
            ("e", KeyAction::Release)
        ]
    );
}

fn key_events(writes: &[Input]) -> Vec<(&str, KeyAction)> {
    writes
        .iter()
        .map(|input| {
            let key = input.key_event().expect("terminal key event");
            (key.key.as_str(), key.action)
        })
        .collect()
}

#[gpui::test]
fn linux_keeps_control_shortcuts_in_fields(cx: &mut TestAppContext) {
    use gpui::{OperatingSystem, PlatformInfo, PlatformTarget};

    let mut desk = Workspace::open(cx);
    cx.platform().set_platform_info(PlatformInfo {
        os: OperatingSystem::Linux,
        target: PlatformTarget::Native,
    });
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_keystrokes("a b c ctrl-a x");
    assert_eq!(desk.state().find.as_deref(), Some("x"));
    desk.cx.simulate_keystrokes("ctrl-z");
    assert_eq!(desk.state().find.as_deref(), Some("abc"));
    desk.cx.simulate_keystrokes("ctrl-y");
    assert_eq!(desk.state().find.as_deref(), Some("x"));
    desk.cx.simulate_keystrokes("escape");
}

fn caret(desk: &mut Workspace, offset: usize) -> gpui::Point<gpui::Pixels> {
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.bounds_for_range(offset..offset, window, cx)
            .expect("caret inside the field")
            .center()
    })
}

#[gpui::test]
fn double_click_replaces_one_unicode_word(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_input("one café two");
    let inside = caret(&mut desk, 6);
    desk.double_click(inside, inside);
    desk.cx.simulate_keystrokes("x");
    assert_eq!(desk.state().find.as_deref(), Some("one x two"));
}

#[gpui::test]
fn double_click_drag_selects_whole_words_in_both_directions(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_input("one café two");
    let [left, start, right] = [1, 6, 10].map(|i| caret(&mut desk, i));
    for (end, range, reversed) in [(left, 0..8, true), (right, 4..12, false)] {
        desk.double_click(start, end);
        let mut ime = input(&mut desk.cx);
        desk.cx.update(|window, cx| {
            let selection = ime.selected_text_range(false, window, cx).unwrap();
            assert_eq!(selection.range, range);
            assert_eq!(selection.reversed, reversed);
        });
    }
}

#[gpui::test]
fn drag_keeps_its_anchor_across_frames_until_release(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_input("abcdef");
    let [left, start, right] = [1, 3, 5].map(|i| caret(&mut desk, i));
    desk.grab(start);
    desk.drag_to(right, Modifiers::none());
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert_eq!(
            ime.selected_text_range(false, window, cx).unwrap().range,
            3..5
        );
    });
    desk.drag_to(left, Modifiers::none());
    desk.release(left, Modifiers::none());
    desk.drag_to(right, Modifiers::none());
    desk.cx.simulate_keystrokes("x");
    assert_eq!(desk.state().find.as_deref(), Some("axdef"));
    let outside = desk.bounds("find-query").top_right() + gpui::point(gpui::px(50.), gpui::px(24.));
    desk.grab(left);
    desk.drag_to(outside, Modifiers::none());
    desk.release(outside, Modifiers::none());
    desk.cx.simulate_keystrokes("y");
    assert_eq!(desk.state().find.as_deref(), Some("ay"));
}

#[gpui::test]
fn a_drag_in_a_scrolled_field_keeps_the_text_under_the_pointer(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_text_in_range(None, &"m".repeat(128), window, cx);
    });
    let [start, end] = [122, 126].map(|i| caret(&mut desk, i));
    desk.grab(start);
    desk.drag_to(end, Modifiers::none());
    desk.release(end, Modifiers::none());
    desk.cx.update(|window, cx| {
        assert_eq!(
            ime.selected_text_range(false, window, cx).unwrap().range,
            122..126
        );
    });
}

#[gpui::test]
fn find_undo_groups_typing_on_each_side_of_a_paste(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.unwrap();
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_keystrokes("a");
    let mut field = input(&mut desk.cx);
    let mut paste = |desk: &mut Workspace, text: &str| {
        desk.cx.update(|window, cx| {
            field.paste(gpui::ClipboardItem::new_string(text.into()), window, cx);
        });
    };
    paste(&mut desk, "\n");
    desk.cx.simulate_keystrokes("b");
    paste(&mut desk, "猫");
    desk.cx.simulate_keystrokes("c d");
    assert_eq!(desk.state().find.as_deref(), Some("ab猫cd"));

    for expected in ["ab猫", "ab", ""] {
        desk.cx.simulate_keystrokes("secondary-z");
        assert_eq!(desk.state().find.as_deref(), Some(expected));
    }
    for expected in ["ab", "ab猫", "ab猫cd"] {
        desk.cx.simulate_keystrokes("secondary-shift-z");
        assert_eq!(desk.state().find.as_deref(), Some(expected));
    }
    assert!(terminal_writes(&mut desk, pane).is_empty());
}

#[gpui::test]
fn field_undo_restores_selection_and_redo_reapplies_the_commit(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.unwrap();
    desk.act(Builtin::FindTerminalText);
    desk.cx
        .simulate_keystrokes("a b c shift-left shift-left x secondary-z");
    assert_eq!(desk.state().find.as_deref(), Some("abc"));
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        let selection = ime.selected_text_range(false, window, cx).unwrap();
        assert_eq!(selection.range, 1..3);
        assert!(selection.reversed);
    });
    desk.cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(desk.state().find.as_deref(), Some("ax"));
    desk.cx
        .simulate_keystrokes("secondary-z y secondary-shift-z");
    assert_eq!(desk.state().find.as_deref(), Some("ay"));
    desk.cx.simulate_keystrokes("escape");
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("secondary-z secondary-shift-z");
    let mut palette = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert_eq!(palette.text_length_utf16(window, cx), Some(0));
    });
    assert!(terminal_writes(&mut desk, pane).is_empty());
}

#[gpui::test]
fn find_accepts_a_platform_commit_once(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    desk.act(Builtin::FindTerminalText);
    desk.cx.update(|window, cx| {
        let mut key = Keystroke::parse("a").unwrap();
        key.key_char = Some("日本語".into());
        window.dispatch_keystroke(key, cx);
    });
    assert_eq!(desk.state().find.as_deref(), Some("日本語"));
    assert!(terminal_writes(&mut desk, pane).is_empty());
}

#[gpui::test]
fn find_moves_and_deletes_by_word(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_keystrokes("o n e space t w o");
    desk.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "alt-left alt-backspace"
    } else {
        "ctrl-left ctrl-backspace"
    });
    assert_eq!(desk.state().find.as_deref(), Some("two"));
}

#[gpui::test]
fn find_paints_the_mark_and_commits_only_the_final_candidate(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    desk.act(Builtin::FindTerminalText);
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_text_in_range(None, "a🐈東京x", window, cx);
        ime.set_selected_text_range(3..5, window, cx);
        ime.replace_and_mark_text_in_range(None, "に", Some(1..1), window, cx);
        assert_eq!(ime.marked_text_range(window, cx), Some(3..4));
        assert_eq!(
            ime.selected_text_range(false, window, cx).unwrap().range,
            4..4
        );
        assert_eq!(ime.text_length_utf16(window, cx), Some(5));
        assert_eq!(
            ime.text_for_range(0..5, &mut None, window, cx).as_deref(),
            Some("a🐈にx")
        );
        assert_eq!(ime.text_for_range(2..4, &mut None, window, cx), None);
    });
    assert_eq!(desk.state().find.as_deref(), Some("a🐈東京x"));
    desk.refresh(REFRESH);
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert!(!window.painted_underlines().is_empty());
        ime.replace_and_mark_text_in_range(None, "にほん", Some(0..2), window, cx);
        assert_eq!(ime.marked_text_range(window, cx), Some(3..6));
        assert_eq!(
            ime.selected_text_range(false, window, cx).unwrap().range,
            3..5
        );
    });
    desk.refresh(REFRESH);
    let bounds = desk.bounds("find-query");
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        let mark = ime.bounds_for_range(3..6, window, cx).unwrap();
        assert!(bounds.contains(&mark.center()));
        assert!(mark.size.width > gpui::px(1.));
        ime.replace_text_in_range(None, "日本", window, cx);
        ime.unmark_text(window, cx);
        assert_eq!(ime.marked_text_range(window, cx), None);
        assert_eq!(
            ime.selected_text_range(false, window, cx).unwrap().range,
            5..5
        );
    });
    desk.refresh(REFRESH);
    assert_eq!(desk.state().find.as_deref(), Some("a🐈日本x"));
    desk.cx.simulate_keystrokes("secondary-z");
    assert_eq!(desk.state().find.as_deref(), Some("a🐈東京x"));
    desk.cx.update(|window, cx| {
        ime.replace_and_mark_text_in_range(None, "候補", None, window, cx);
    });
    desk.cx
        .simulate_keystrokes("secondary-z escape secondary-shift-z");
    assert_eq!(desk.state().find.as_deref(), Some("a🐈日本x"));
    assert!(terminal_writes(&mut desk, pane).is_empty());
}

#[gpui::test]
fn cancel_restores_the_selection_and_late_input_cannot_follow_focus(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("o n e shift-left shift-left");
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_and_mark_text_in_range(None, "候補", None, window, cx);
    });
    desk.cx.simulate_keystrokes("down enter escape");
    desk.cx.update(|window, cx| {
        let selection = ime
            .selected_text_range(false, window, cx)
            .expect("palette is open");
        assert_eq!(selection.range, 1..3);
        assert!(selection.reversed);
        assert_eq!(
            ime.text_for_range(0..3, &mut None, window, cx).as_deref(),
            Some("one")
        );
        ime.replace_and_mark_text_in_range(None, "次", None, window, cx);
    });
    desk.act(Builtin::FindTerminalText);
    desk.cx.update(|window, cx| {
        assert!(!ime.accepts_text_input(window, cx));
        ime.replace_text_in_range(None, "late", window, cx);
    });
    assert_eq!(desk.state().find.as_deref(), Some(""));
    let mut find = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        find.replace_and_mark_text_in_range(None, "猫", None, window, cx);
        find.replace_text_in_range(Some(0..1), "", window, cx);
        assert_eq!(find.marked_text_range(window, cx), None);
    });
    desk.cx.simulate_keystrokes("escape");
    desk.cx
        .update(|window, cx| find.replace_text_in_range(None, "late", window, cx));
    assert!(terminal_writes(&mut desk, pane).is_empty());
    desk.cx.simulate_keystrokes("z");
    let writes = terminal_writes(&mut desk, pane);
    assert_eq!(
        key_events(&writes),
        [("z", KeyAction::Press), ("z", KeyAction::Release)]
    );
}

#[gpui::test]
fn sidebar_filter_publishes_a_commit_and_clears_on_escape(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let field = desk.bounds("filter-sidebar");
    desk.cx.simulate_click(field.center(), Modifiers::none());
    let mut ime = input(&mut desk.cx);
    let filter = |desk: &mut Workspace| {
        desk.cx.update(|_, cx| {
            desk.driver
                .desktop
                .read(cx)
                .machines
                .sidebar_filter(cx)
                .to_owned()
        })
    };
    desk.cx.simulate_keystrokes("a b");
    desk.cx
        .update(|window, cx| ime.replace_and_mark_text_in_range(None, "문", None, window, cx));
    assert_eq!(filter(&mut desk), "ab");
    desk.cx
        .update(|window, cx| ime.replace_text_in_range(None, "문서", window, cx));
    assert_eq!(filter(&mut desk), "ab문서");
    desk.cx.simulate_keystrokes("enter");
    assert_eq!(filter(&mut desk), "ab문서");
    desk.act(Builtin::FilterSidebar);
    desk.cx.simulate_keystrokes("escape");
    assert_eq!(filter(&mut desk), "");
}

#[gpui::test]
fn each_rename_accepts_text_and_rejects_the_last_editors_commit(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.group_main();
    desk.cx.simulate_accessibility_activation();
    let mut last: Option<Box<dyn gpui::InputHandler>> = None;
    for action in [
        Builtin::RenamePane,
        Builtin::RenameTab,
        Builtin::RenameSession,
    ] {
        desk.act(action);
        if action == Builtin::RenameSession {
            desk.cx.simulate_keystrokes("enter");
        }
        desk.refresh(REFRESH);
        let mut ime = input(&mut desk.cx);
        desk.cx.update(|window, cx| {
            let app = desk.driver.desktop.read(cx);
            let palette = app.overlay.palette.as_ref().expect("rename field");
            assert!(matches!(
                (&palette.page, action),
                (Page::Entry(NameEntry::Pane(_)), Builtin::RenamePane)
                    | (Page::Entry(NameEntry::Tab(_)), Builtin::RenameTab)
                    | (
                        Page::Entry(NameEntry::Session(Some(_))),
                        Builtin::RenameSession
                    )
            ));
            ime.replace_and_mark_text_in_range(None, "bian", None, window, cx);
            ime.replace_text_in_range(None, "编辑", window, cx);
            if let Some(old) = &mut last {
                old.replace_text_in_range(None, "late", window, cx);
            }
            assert_eq!(
                ime.text_for_range(0..2, &mut None, window, cx).as_deref(),
                Some("编辑")
            );
            assert_eq!(ime.text_length_utf16(window, cx), Some(2));
        });
        assert!(
            accessible_nodes(&mut desk, true)
                .to_string()
                .contains("编辑")
        );
        desk.cx.simulate_keystrokes("escape");
        last = Some(ime);
    }
}

#[gpui::test]
fn selection_and_deletion_follow_words_and_line_ends(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_text_in_range(None, "café 猫 test", window, cx);
    });
    desk.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "alt-shift-left"
    } else {
        "ctrl-shift-left"
    });
    desk.cx.update(|window, cx| {
        let selection = ime.selected_text_range(false, window, cx).unwrap();
        assert_eq!(selection.range, 7..11);
        assert!(selection.reversed);
    });
    desk.cx.simulate_keystrokes("ctrl-x home ctrl-v");
    assert_eq!(desk.state().find.as_deref(), Some("testcafé 猫 "));
    desk.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-left alt-delete"
    } else {
        "home ctrl-delete"
    });
    let expected = if cfg!(target_os = "macos") {
        " 猫 "
    } else {
        "猫 "
    };
    assert_eq!(desk.state().find.as_deref(), Some(expected));
    desk.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-right cmd-backspace"
    } else {
        "end shift-home backspace"
    });
    assert_eq!(desk.state().find.as_deref(), Some(""));
    desk.cx.simulate_keystrokes("a b c home right");
    desk.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-delete"
    } else {
        "shift-end delete"
    });
    assert_eq!(desk.state().find.as_deref(), Some("a"));
}

#[gpui::test]
fn shift_click_selects_from_the_keyboard_anchor(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_keystrokes("a b c d e home right");
    let mut ime = input(&mut desk.cx);
    let point = desk.cx.update(|window, cx| {
        let point = ime.bounds_for_range(4..4, window, cx).unwrap().center();
        assert_eq!(ime.character_index_for_point(point, window, cx), Some(4));
        point
    });
    desk.cx.simulate_click(point, Modifiers::shift());
    desk.cx.simulate_keystrokes("x");
    assert_eq!(desk.state().find.as_deref(), Some("axe"));
}

#[gpui::test]
fn word_right_uses_the_host_keyboard_convention(cx: &mut TestAppContext) {
    use gpui::{OperatingSystem, PlatformInfo, PlatformTarget};

    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_text_in_range(None, "one, two", window, cx);
    });
    for (os, key, end) in [
        (OperatingSystem::Mac, "alt-shift-right", 3),
        (OperatingSystem::Linux, "ctrl-shift-right", 5),
    ] {
        cx.platform().set_platform_info(PlatformInfo {
            os,
            target: PlatformTarget::Native,
        });
        desk.cx.simulate_keystrokes("home");
        desk.cx.simulate_keystrokes(key);
        desk.cx.update(|window, cx| {
            let selection = ime.selected_text_range(false, window, cx).unwrap();
            assert_eq!(selection.range, 0..end, "{os:?}");
            assert!(!selection.reversed);
        });
    }
}

#[gpui::test]
fn deactivation_discards_only_the_mark_and_retires_the_handler(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.update(|window, _| window.activate_window());
    desk.act(Builtin::FindTerminalText);
    desk.cx.simulate_keystrokes("a b shift-left");
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert!(window.is_window_active());
        ime.replace_and_mark_text_in_range(None, "候補", None, window, cx);
    });
    desk.cx.deactivate_window();
    desk.refresh(REFRESH);
    desk.cx.update(|window, cx| {
        assert!(!window.is_window_active());
        ime.replace_text_in_range(None, "late", window, cx);
        window.activate_window();
    });
    desk.refresh(REFRESH);
    let mut next = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert!(!ime.accepts_text_input(window, cx));
        assert_eq!(next.marked_text_range(window, cx), None);
        assert_eq!(
            next.selected_text_range(false, window, cx).unwrap().range,
            1..2
        );
        next.replace_text_in_range(None, "好", window, cx);
    });
    assert_eq!(desk.state().find.as_deref(), Some("a好"));
}

#[gpui::test]
fn explicit_utf16_ranges_include_the_previous_mark(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::FindTerminalText);
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_text_in_range(None, "🐈東京x", window, cx);
        ime.replace_text_in_range(Some(1..2), "invalid", window, cx);
        ime.replace_and_mark_text_in_range(Some(2..4), "ひら", Some(0..1), window, cx);
        ime.replace_and_mark_text_in_range(Some(3..4), "らがな", Some(3..3), window, cx);
        assert_eq!(ime.marked_text_range(window, cx), Some(3..6));
        assert_eq!(
            ime.text_for_range(0..7, &mut None, window, cx).as_deref(),
            Some("🐈ひらがなx")
        );
        ime.replace_text_in_range(Some(3..6), "ラガナ", window, cx);
        ime.unmark_text(window, cx);
    });
    assert_eq!(desk.state().find.as_deref(), Some("🐈ひラガナx"));
}

#[gpui::test]
fn an_altgr_character_precedes_a_physical_shortcut(cx: &mut TestAppContext) {
    use super::shortcuts::press;
    use gpui::{NativeKeyCode, PlatformInput};

    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = { bindings = { ["ctrl+alt+physical:16"] = "window.new" } } }"#,
    );
    desk.act(Builtin::FindTerminalText);
    let mut event = press("ctrl-alt-q", NativeKeyCode::Evdev(16));
    event.keystroke.key_char = Some("@".to_owned());
    event.prefer_character_input = true;
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert!(
            window
                .dispatch_event(PlatformInput::KeyDown(event), cx)
                .propagate
        );
        assert_eq!(ime.text_length_utf16(window, cx), Some(0));
        ime.replace_text_in_range(None, "@", window, cx);
    });
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(desk.state().find.as_deref(), Some("@"));
}

#[gpui::test]
fn private_answer_hides_marked_and_committed_text(cx: &mut TestAppContext) {
    use crate::actions::HostTask;

    let mut desk = Workspace::open(cx);
    let pane = desk.state().focus.expect("terminal");
    desk.cx.simulate_accessibility_activation();
    let (tx, rx) = async_channel::bounded(1);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.overlay.run_connect_palette(
                &mut app.workspace,
                &mut app.input,
                Some("Password".into()),
            );
            app.overlay.palette.as_mut().unwrap().host_task = HostTask::Connecting {
                _task: gpui::Task::ready(()),
                question: Some((String::from("atlas").into(), tx)),
            };
            cx.notify();
        });
    });
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_and_mark_text_in_range(None, "かな", None, window, cx);
        assert_eq!(ime.marked_text_range(window, cx), Some(0..2));
        assert_eq!(ime.text_for_range(0..2, &mut None, window, cx), None);
    });
    desk.refresh(REFRESH);
    assert!(
        !accessible_nodes(&mut desk, true)
            .to_string()
            .contains("かな")
    );
    desk.cx.simulate_keystrokes("enter");
    assert!(rx.is_empty());
    desk.cx.update(|window, cx| {
        ime.replace_text_in_range(None, "仮名", window, cx);
        assert_eq!(ime.text_for_range(0..2, &mut None, window, cx), None);
    });
    desk.refresh(REFRESH);
    assert!(
        !accessible_nodes(&mut desk, true)
            .to_string()
            .contains("仮名")
    );
    desk.cx
        .simulate_keystrokes("secondary-z secondary-a secondary-x enter");
    assert_eq!(rx.try_recv().unwrap(), "仮名");
    desk.cx
        .update(|window, cx| assert!(!ime.accepts_text_input(window, cx)));
    assert!(terminal_writes(&mut desk, pane).is_empty());
}

#[gpui::test]
fn pane_menu_can_start_a_query_with_a_marked_character(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let menu = desk.bounds("pane-menu-1");
    desk.cx.simulate_click(menu.center(), Modifiers::none());
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("picker-query").is_none());
    let mut ime = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        ime.replace_and_mark_text_in_range(None, "ひ", None, window, cx);
    });
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("picker-query").is_some());
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("picker-query").is_none());
    desk.cx.simulate_keystrokes("s p");
    desk.refresh(REFRESH);
    let mut query = input(&mut desk.cx);
    desk.cx.update(|window, cx| {
        assert_eq!(
            query.text_for_range(0..2, &mut None, window, cx).as_deref(),
            Some("sp")
        );
    });
}
