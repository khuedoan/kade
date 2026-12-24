use super::super::accessible_labels;
use super::{
    Builtin, Event, REFRESH, Workspace, confirm_move, four_tabs, hold_reply, orders, refused,
    reply, snapshot,
};
#[cfg(target_os = "macos")]
use crate::actions::shortcuts;
use crate::actions::{Command, Page, SessionMenuAction, SessionTabs, TabAction, TabMark};
use crate::hosts::HostViewId;
use crate::scene::{self, Driver, HostEvent, Input};
use crate::session::test_session;
use crate::workspace::View;
use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px};
use kade_client::api::close_id;
use kade_client::workspace::close::{CloseEvent, UndoTarget};
use kade_protocol::api::session::SessionView;
use kade_terminal::{CellSize, Engine};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use std::{array, mem};

fn pair(cx: &mut TestAppContext) -> (Workspace, Driver) {
    pair_with_icons(cx, true)
}

fn pair_with_icons(cx: &mut TestAppContext, icons: bool) -> (Workspace, Driver) {
    let catalog = snapshot(&mut four_tabs(cx));
    let mut desk =
        super::super::host::with_hosts(cx, [scene::local_host(), scene::local_host()], icons);
    let second = desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let id = app.other_hosts(cx).next().expect("second machine").0;
            app.machines.host_view(id, cx).expect("connected machine")
        })
    });
    let first = desk.driver.clone();
    for machine in [first.desktop.clone(), second] {
        desk.driver.desktop = machine;
        desk.cx.update(|_, cx| {
            if !desk.driver.desktop.read(cx).workspace.catalog().connected() {
                desk.driver.desktop.update(cx, scene::connect);
            }
        });
        desk.catalog(|_, next| *next = catalog.clone());
        let pane = desk.state().focus.expect("attached shell");
        desk.reply(pane, HostEvent::Ready);
        assert_eq!(orders(&mut desk).0, "ABCD", "all four tabs must be listed");
        assert_eq!(desk.state().tabs, 1, "only A should have a view");
    }
    let other = mem::replace(&mut desk.driver, first);
    (desk, other)
}

fn rows(desk: &mut Workspace) -> [[Point<Pixels>; 4]; 2] {
    let active = desk.bounds("tab-options").center();
    desk.cx.update(|_, cx| {
        let rows: Vec<_> = (0..)
            .map_while(|n| desk.driver.sidebar_row(n, cx))
            .collect();
        let first = rows
            .iter()
            .position(|row| row.contains(&active))
            .expect("active tab");
        assert_eq!(rows.len() % 2, 0, "two identical machines {rows:?}");
        array::from_fn(|machine| {
            array::from_fn(|i| rows[first + machine * (rows.len() / 2) + i].center())
        })
    })
}

fn drag(desk: &mut Workspace, from: Point<Pixels>, to: Point<Pixels>) {
    desk.grab(from);
    desk.drag_to(from + point(px(18.), px(0.)), Modifiers::none());
    desk.drag_to(to, Modifiers::none());
    desk.release(to, Modifiers::none());
}

fn menu(desk: &mut Workspace, row: Point<Pixels>) {
    desk.cx
        .simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
    desk.cx
        .simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
    desk.refresh(REFRESH);
}

fn visible(desk: &mut Workspace) -> Driver {
    desk.cx.update(|window, cx| {
        window
            .root::<scene::Workspace>()
            .flatten()
            .expect("workspace")
            .read(cx)
            .driver(cx)
    })
}

fn select(desk: &mut Workspace, name: &str) {
    let front = visible(desk);
    let steps = desk.cx.update(|w, cx| {
        let app = front.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().expect("visible menu");
        app.palette_items(palette, w, cx)
            .iter()
            .position(|(_, label, _)| *label == name)
            .unwrap_or_else(|| panic!("missing {name}"))
    });
    for _ in 0..steps {
        desk.cx.simulate_keystrokes("down");
    }
}

fn choose(desk: &mut Workspace, name: &str) {
    select(desk, name);
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(REFRESH);
}

fn shell_bytes(desk: &mut Workspace, machine: &Driver) -> Vec<u8> {
    let host = Engine::try_new(scene::GridSize::INITIAL, CellSize::default()).expect("shell");
    desk.cx.update(|_, cx| {
        let pane = machine
            .desktop
            .read(cx)
            .workspace
            .focused_pane()
            .expect("shell");
        let mut bytes = Vec::new();
        for input in machine.drain(pane, cx).expect("input stream") {
            match input {
                Input::Intent(view) => {
                    bytes.extend(host.admit(view.intent).expect("key").unwrap_or_default());
                }
                Input::UserBytes(text) => bytes.extend(text),
                _ => {}
            }
        }
        bytes
    })
}

fn type_on_first(desk: &mut Workspace, other: &Driver) {
    desk.cx.simulate_keystrokes("x");
    let first = desk.driver.clone();
    assert_eq!(
        [shell_bytes(desk, &first), shell_bytes(desk, other)],
        [b"x".to_vec(), vec![]],
        "only the original shell should receive the next key"
    );
    assert_eq!(
        visible(desk).desktop,
        first.desktop,
        "the menu switched machines"
    );
}

#[gpui::test]
fn dismissing_another_machines_menu_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let row = rows(&mut desk)[1][1];
    menu(&mut desk, row);
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    type_on_first(&mut desk, &other);
    menu(&mut desk, row);
    desk.cx
        .simulate_click(point(px(950.), px(500.)), Modifiers::none());
    desk.refresh(REFRESH);
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn the_tab_menu_changes_only_the_clicked_tab_and_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let catalog = snapshot(&mut desk);
    for (action, muted, unread) in [
        ("Mute tab", true, false),
        ("Mark tab unread", true, true),
        ("Unmute tab", false, true),
        ("Mark tab read", false, false),
    ] {
        let row = rows(&mut desk)[1][1];
        menu(&mut desk, row);
        choose(&mut desk, action);
        type_on_first(&mut desk, &other);
        desk.cx.update(|_, cx| {
            for machine in [&desk.driver, &other] {
                let view = &machine.desktop.read(cx).workspace;
                assert_eq!(view.tabs().len(), 1);
                assert_eq!(view.tabs().current().id, catalog.windows[0].id);
                for tab in &catalog.windows {
                    let marks = view.marks(tab.id);
                    let expected =
                        if machine.desktop == other.desktop && tab.id == catalog.windows[1].id {
                            (muted, unread)
                        } else {
                            (false, false)
                        };
                    assert_eq!(
                        (marks.muted, marks.unread),
                        expected,
                        "{action} on {}",
                        tab.layout.name
                    );
                }
            }
        });
    }
}

#[gpui::test]
fn a_refused_background_reorder_shows_its_reason_in_the_visible_window(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    let list = rows(&mut desk);
    drag(&mut desk, list[1][1], list[1][3]);
    let first = mem::replace(&mut desk.driver, other);
    assert_eq!(orders(&mut desk).0, "ACDB");
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    assert_eq!(orders(&mut desk).0, "ACD");
    let other = mem::replace(&mut desk.driver, first);
    assert_eq!(orders(&mut desk).0, "ABCD");
    let labels = accessible_labels(&mut desk, true);
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("2 · ") && label.contains("The tab changed.")),
        "{labels:?}"
    );
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn a_late_close_refusal_identifies_the_machine_and_keeps_the_current_shell(
    cx: &mut TestAppContext,
) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.feedback.show("Current notice", cx);
        });
        other.desktop.update(cx, |app, cx| {
            let run = app.workspace.catalog().live().unwrap().version.epoch;
            app.update_event(Event::Close(run, Err(refused("Selection changed"))), cx);
        });
    });
    assert!(
        accessible_labels(&mut desk, true)
            .iter()
            .any(|label| label == "Current notice")
    );
    desk.refresh(Duration::from_secs(6));
    let labels = accessible_labels(&mut desk, true);
    assert!(
        labels.iter().any(|label| label.starts_with("2 · ")
            && label.ends_with("Cannot close selection. Selection changed")),
        "{labels:?}"
    );
    type_on_first(&mut desk, &other);
    desk.refresh(Duration::from_secs(6));
    for machine in [&desk.driver, &other] {
        desk.cx.update(|_, cx| {
            assert_eq!(machine.desktop.read(cx).feedback.current_message(), None);
        });
    }
}

fn report_close(desk: &mut Workspace) {
    let old = snapshot(desk);
    let tab = &old.windows[1];
    let mut version = old.catalog.version;
    version.revision += 1;
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let target = UndoTarget::Tabs {
                close: close_id(),
                focus: vec![(tab.id, tab.layout.blocks[0])],
            };
            app.update_event(
                Event::Close(
                    version.epoch,
                    Ok(CloseEvent {
                        target,
                        name: "B".into(),
                        version,
                        expires: Some(Instant::now() + Duration::from_secs(60)),
                    }),
                ),
                cx,
            );
        });
    });
}

fn check_remote_undo(desk: &mut Workspace, other: &Driver) {
    assert_eq!(
        visible(desk).desktop,
        other.desktop,
        "Undo opened the wrong machine"
    );
    desk.cx.update(|_, cx| {
        assert!(
            other.desktop.read(cx).workspace.undo_holds_input(),
            "Undo missed the remote close"
        );
        assert!(
            !desk.driver.desktop.read(cx).workspace.undo_holds_input(),
            "Undo took input from the original shell"
        );
    });
}

#[gpui::test]
fn a_remote_close_offers_undo_on_the_original_machine_without_stealing_input(
    cx: &mut TestAppContext,
) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    let first = mem::replace(&mut desk.driver, other);
    report_close(&mut desk);
    desk.refresh(REFRESH);
    assert!(
        desk.cx.debug_bounds("undo-close").is_none(),
        "wait for the host catalog"
    );
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    let other = mem::replace(&mut desk.driver, first);
    let labels = accessible_labels(&mut desk, true);
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("2 · ") && label.ends_with("Closed B")),
        "{labels:?}"
    );
    type_on_first(&mut desk, &other);
    let button = desk.bounds("undo-close").center();
    desk.cx.simulate_click(button, Modifiers::none());
    desk.refresh(REFRESH);
    check_remote_undo(&mut desk, &other);
}

#[gpui::test]
fn undo_close_in_the_palette_reaches_the_other_machine(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let first = mem::replace(&mut desk.driver, other);
    report_close(&mut desk);
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    let other = mem::replace(&mut desk.driver, first);
    desk.act(Builtin::OpenCommandPalette);
    choose(&mut desk, "Undo close");
    check_remote_undo(&mut desk, &other);
}

fn two_closes(cx: &mut TestAppContext) -> (Workspace, Driver) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    report_close(&mut desk);
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    let first = mem::replace(&mut desk.driver, other);
    report_close(&mut desk);
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    let other = mem::replace(&mut desk.driver, first);
    let labels = accessible_labels(&mut desk, true);
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("2 · ") && label.ends_with("Closed B")),
        "{labels:?}"
    );
    (desk, other)
}

#[gpui::test]
fn undo_close_uses_the_visible_offer_when_both_machines_closed_b(cx: &mut TestAppContext) {
    let (mut desk, other) = two_closes(cx);
    desk.act(Builtin::UndoClose);
    check_remote_undo(&mut desk, &other);
    desk.cx.update(|_, cx| {
        assert_eq!(
            desk.driver
                .desktop
                .read(cx)
                .workspace
                .undo_offer()
                .unwrap()
                .name
                .as_ref(),
            "B"
        );
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_undo_shortcut_targets_the_close_in_the_notice(cx: &mut TestAppContext) {
    let (mut desk, other) = two_closes(cx);
    desk.cx.simulate_keystrokes("cmd-shift-t");
    desk.refresh(REFRESH);
    check_remote_undo(&mut desk, &other);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_undo_menu_targets_the_close_in_the_notice(cx: &mut TestAppContext) {
    let (mut desk, other) = two_closes(cx);
    super::super::menus::install(&mut desk);
    super::super::menus::choose(&mut desk, "Undo Close");
    check_remote_undo(&mut desk, &other);
}

#[gpui::test]
fn a_disconnected_undo_target_does_not_redirect_the_key_to_the_older_close(
    cx: &mut TestAppContext,
) {
    let (mut desk, other) = two_closes(cx);
    desk.cx.update(|w, cx| {
        other.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
        });
        desk.driver.desktop.update(cx, |app, cx| {
            app.run(&Builtin::UndoClose.into(), w, cx);
            assert_eq!(
                app.feedback.current_message(),
                Some("This close can no longer be undone.")
            );
            assert!(
                app.workspace.undo_offer().is_some(),
                "the earlier close must still be available"
            );
        });
    });
    type_on_first(&mut desk, &other);
}

fn check_late_notice(desk: &mut Workspace, other: &Driver, message: &str) {
    desk.refresh(REFRESH);
    let labels = accessible_labels(desk, true);
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("2 · ") && label.ends_with(message)),
        "{labels:?}"
    );
    type_on_first(desk, other);
}

#[gpui::test]
fn a_late_pane_rename_refusal_reaches_the_typing_machine(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    desk.cx.update(|_, cx| {
        other.desktop.update(cx, |app, cx| {
            let id = app.workspace.focused_pane().unwrap();
            let process = app.workspace.panes()[&id].process.unwrap();
            app.workspace.set_pane_label(id, Some("Revised".into()));
            let request = app
                .workspace
                .catalog()
                .pending_rename(process)
                .unwrap()
                .clone();
            app.update_event(
                Event::PaneRenamed(id, request, Err(refused("Name refused"))),
                cx,
            );
        });
    });
    check_late_notice(
        &mut desk,
        &other,
        "Could not confirm the pane name. Name refused",
    );
}

#[gpui::test]
fn a_late_split_refusal_reaches_the_typing_machine(cx: &mut TestAppContext) {
    use kade_client::session::structure::Reply;
    use kade_protocol::api::window::SplitDirection;

    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    desk.cx.update(|w, cx| {
        other.desktop.update(cx, |app, cx| {
            let tab = app.workspace.tabs().current().id;
            assert!(app.try_run(&Builtin::Split(SplitDirection::Right).into(), w, cx));
            let request = app
                .workspace
                .catalog()
                .write_in_flight(tab)
                .unwrap()
                .clone();
            app.update_event(
                Event::Structure(Reply::Edited(request, Err(refused("Split refused")))),
                cx,
            );
        });
    });
    check_late_notice(&mut desk, &other, "Split refused");
}

#[gpui::test]
fn a_vanished_tab_on_a_background_machine_reports_the_failed_drag(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    let first = mem::replace(&mut desk.driver, other);
    let tab = snapshot(&mut desk).windows[1].id;
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    let other = mem::replace(&mut desk.driver, first);
    desk.cx.update(|_, cx| {
        other
            .desktop
            .update(cx, |app, cx| app.open_tab_window_by_id(tab, cx));
    });
    check_late_notice(&mut desk, &other, "This tab is no longer open on the host.");
}

#[gpui::test]
fn a_private_notice_stays_on_its_machine_when_a_reorder_fails(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    let list = rows(&mut desk);
    drag(&mut desk, list[1][1], list[1][3]);
    let first = mem::replace(&mut desk.driver, other);
    let edit = hold_reply(&mut desk);
    desk.cx.update(|_, cx| {
        first.desktop.update(cx, |app, cx| {
            app.feedback.show("Current notice", cx);
        });
        desk.driver.desktop.update(cx, |app, cx| {
            app.workspace.record_host_name("Build".into(), cx);
            app.feedback.defer("Private notice");
        });
    });
    reply(&mut desk, &edit, Err(refused("Move refused")));
    assert_eq!(orders(&mut desk).0, "ABCD");
    let other = mem::replace(&mut desk.driver, first);
    assert!(
        accessible_labels(&mut desk, true)
            .iter()
            .any(|label| label == "Current notice")
    );
    desk.refresh(Duration::from_secs(6));
    let labels = accessible_labels(&mut desk, true);
    assert!(
        labels
            .iter()
            .any(|label| label.contains("Build") && label.contains("Move refused")),
        "{labels:?}"
    );
    assert!(!labels.iter().any(|label| label.contains("Private notice")));
    type_on_first(&mut desk, &other);
    desk.refresh(Duration::from_secs(6));
    desk.act(Builtin::NextHost);
    assert_eq!(visible(&mut desk).desktop, other.desktop);
    let labels = accessible_labels(&mut desk, true);
    assert!(labels.iter().any(|label| label.contains("Private notice")));
    assert!(!labels.iter().any(|label| label.contains("Move refused")));
    desk.refresh(Duration::from_secs(6));
    desk.driver = other;
    reply(&mut desk, &edit, Err(refused("Stale reply")));
    assert!(
        !accessible_labels(&mut desk, true)
            .iter()
            .any(|label| label.contains("Stale reply"))
    );
}
