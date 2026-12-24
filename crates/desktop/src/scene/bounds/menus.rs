//! Exercise the registered macOS menu actions and the keyboard in the same window.

use super::{Builtin, REFRESH, Workspace, file_panes};
use crate::actions::Page;
use crate::actions::shortcuts::Shortcuts;
use crate::platform::macos;
use gpui::{OwnedMenuItem, TestAppContext};
use kade_protocol::api::client::prompt::{ClientPrompt, PromptAnswer};

fn with_menus(cx: &mut TestAppContext) -> Workspace {
    let mut desk = Workspace::open(cx);
    install(&mut desk);
    desk
}

pub(super) fn install(desk: &mut Workspace) {
    desk.cx.update(|window, cx| {
        macos::set_menus(cx, &Shortcuts::default());
        window.activate_window();
    });
    desk.refresh(REFRESH);
}

pub(super) fn choose(desk: &mut Workspace, label: &str) {
    desk.cx.update(|window, cx| {
        let action = cx
            .get_menus()
            .expect("application menu")
            .into_iter()
            .flat_map(|menu| menu.items)
            .find_map(|item| match item {
                OwnedMenuItem::Action { name, action, .. } if name == label => Some(action),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing menu item {label}"));
        window.dispatch_action(action, cx);
    });
    desk.refresh(REFRESH);
}

fn query(desk: &mut Workspace) -> String {
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        app.overlay
            .palette
            .as_ref()
            .expect("open query")
            .query
            .as_str()
            .to_owned()
    })
}

#[gpui::test]
fn close_pane_needs_the_file_to_have_focus(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    let shell = desk.state().focus.expect("terminal");
    let id = file_panes::open_file(&mut desk);
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("f i l e cmd-w");
    assert_eq!(query(&mut desk), "file");

    choose(&mut desk, "Close Pane");
    assert_eq!(query(&mut desk), "file");
    desk.cx.update(|_, cx| {
        assert!(
            desk.driver
                .desktop
                .read(cx)
                .workspace
                .file_panes()
                .get(id)
                .is_some()
        );
    });

    desk.cx.simulate_keystrokes("escape");
    choose(&mut desk, "Close Pane");
    assert_eq!(desk.state().focus, Some(shell));
    desk.cx.simulate_keystrokes("z");
    desk.cx.update(|_, cx| {
        let events = desk.driver.drain(shell, cx).expect("live terminal");
        let text: Vec<_> = events
            .iter()
            .filter(|input| input.requests_focus())
            .filter_map(|input| input.key_event()?.text.as_deref())
            .collect();
        assert_eq!(text, ["z"]);
    });
}

#[gpui::test]
fn find_accepts_edit_actions_and_keeps_its_query(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    choose(&mut desk, "Find…");
    desk.cx.simulate_keystrokes("o n e cmd-p cmd-f");
    assert_eq!(desk.state().find.as_deref(), Some("one"));

    choose(&mut desk, "Find Pane…");
    choose(&mut desk, "Find…");
    assert_eq!(desk.state().find.as_deref(), Some("one"));

    choose(&mut desk, "Select All");
    choose(&mut desk, "Copy");
    desk.cx.simulate_keystrokes("t w o");
    assert_eq!(desk.state().find.as_deref(), Some("two"));
    choose(&mut desk, "Select All");
    choose(&mut desk, "Paste");
    assert_eq!(desk.state().find.as_deref(), Some("one"));
}

#[gpui::test]
fn find_pane_can_replace_the_command_palette(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    let pane_picker_open = |desk: &mut Workspace| {
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            matches!(
                app.overlay.palette.as_ref().map(|palette| &palette.page),
                Some(Page::Panes { .. })
            )
        })
    };

    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("cmd-p");
    assert!(pane_picker_open(&mut desk));
    desk.cx.simulate_keystrokes("escape");

    desk.act(Builtin::OpenCommandPalette);
    choose(&mut desk, "Find Pane…");
    assert!(pane_picker_open(&mut desk));
}

#[gpui::test]
fn a_prompt_keeps_its_reply_channel_and_accepts_field_edits(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    let (tx, rx) = async_channel::bounded(1);
    let prompt = ClientPrompt::Choose {
        label: "Choose a branch".into(),
        choices: vec!["alpha".into(), "beta".into()],
    };
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.script_prompt(prompt, tx, cx).expect("prompt");
        });
    });
    desk.refresh(REFRESH);

    desk.cx.simulate_keystrokes("a cmd-w");
    choose(&mut desk, "Close Pane");
    assert_eq!(query(&mut desk), "a");
    choose(&mut desk, "Select All");
    desk.cx.simulate_keystrokes("b e t a enter");
    assert_eq!(rx.try_recv(), Ok(PromptAnswer::Text("beta".into())));
}

#[gpui::test]
fn copy_mode_keeps_focus(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    desk.act(Builtin::EnterCopyMode);
    desk.cx.simulate_keystrokes("cmd-p");
    choose(&mut desk, "Find Pane…");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.keyboard.copy_mode.is_some() && app.overlay.palette.is_none());
    });
}

#[gpui::test]
fn edit_targets_the_copy_mode_find_field(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    desk.act(Builtin::EnterCopyMode);
    desk.cx.simulate_keystrokes("/ a b");
    choose(&mut desk, "Select All");
    desk.cx.simulate_keystrokes("z");
    assert_eq!(desk.state().find.as_deref(), Some("z"));

    choose(&mut desk, "Find Pane…");
    assert_eq!(desk.state().find.as_deref(), Some("z"));
    desk.cx.simulate_keystrokes("escape");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.keyboard.copy_mode.is_some() && app.overlay.palette.is_none());
    });
}

#[gpui::test]
fn find_leaves_uncommitted_text_in_the_terminal(cx: &mut TestAppContext) {
    let mut desk = with_menus(cx);
    let shell = desk.state().focus.expect("active terminal");
    desk.cx
        .update(|window, cx| desk.driver.mark_text(shell, "abc", window, cx));
    desk.refresh(REFRESH);
    desk.cx.simulate_keystrokes("cmd-f");
    assert!(desk.state().find.is_none());
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.composition(shell).is_some());
    });

    choose(&mut desk, "Find…");
    assert!(desk.state().find.is_none());
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.input.composition(shell).is_some());
    });
}

#[gpui::test]
fn a_position_override_leaves_quit_on_other_positions(cx: &mut TestAppContext) {
    use super::shortcuts::{press, send};
    use gpui::NativeKeyCode::Mac;
    use std::cell::Cell;
    use std::rc::Rc;

    let mut desk = Workspace::with_settings(
        cx,
        r#"return { shortcuts = {
            bindings = {
                ["cmd+physical:16"] = "window.new",
                ["ctrl+g"] = "mode.enter resize",
            },
            modes = { resize = { bindings = { x = "window.new" } } },
        } }"#,
    );
    let quits = Rc::new(Cell::new(0));
    desk.cx.update(|window, cx| {
        let shortcuts = desk.driver.desktop.read(cx).input.shortcuts.clone();
        macos::set_menus(cx, &shortcuts);
        let quits = Rc::clone(&quits);
        cx.on_action(move |_: &macos::Quit, _| quits.set(quits.get() + 1));
        window.activate_window();
    });
    desk.refresh(REFRESH);

    send(&mut desk, press("cmd-q", Mac(0x0c)));
    assert_eq!(quits.get(), 0);
    assert_eq!(desk.state().tabs, 2);
    send(&mut desk, press("cmd-q", Mac(0x00)));
    assert_eq!(quits.get(), 1);
    assert_eq!(desk.state().tabs, 2);

    desk.cx.simulate_keystrokes("ctrl-g");
    send(&mut desk, press("cmd-q", Mac(0x00)));
    assert_eq!(
        quits.get(),
        2,
        "an unrelated mode must leave Quit available"
    );
}
