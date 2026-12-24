use super::keyboard::terminal_writes;
use super::{Builtin, REFRESH, Workspace, accessible_nodes};
use crate::actions::{NameEntry, Page};
use crate::components::query_field::probe::input;
use gpui::{Keystroke, Modifiers, TestAppContext};

#[gpui::test]
fn mac_control_a_and_e_move_without_replacing_the_line(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    cx.set_platform_info(gpui::PlatformInfo {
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
    let keys: Vec<_> = writes
        .iter()
        .filter_map(|input| input.key_event())
        .collect();
    assert!(matches!(keys.as_slice(), [a, e] if a.key == "a" && e.key == "e"));
}

#[gpui::test]
fn linux_keeps_control_shortcuts_in_fields(cx: &mut TestAppContext) {
    use gpui::{OperatingSystem, PlatformInfo, PlatformTarget};

    let mut desk = Workspace::open(cx);
    cx.set_platform_info(PlatformInfo {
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
