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

#[gpui::test]
fn open_from_another_machines_menu_selects_the_requested_shell(cx: &mut TestAppContext) {
    for tab in [0, 1] {
        let (mut desk, other) = pair(cx);
        let expected = snapshot(&mut desk).windows[tab].id;
        let row = rows(&mut desk)[1][tab];
        menu(&mut desk, row);
        assert_eq!(visible(&mut desk).desktop, desk.driver.desktop);
        choose(&mut desk, "Open tab");
        assert_eq!(visible(&mut desk).desktop, other.desktop);
        let first = mem::replace(&mut desk.driver, other.clone());
        let state = desk.state();
        assert_eq!(state.tab, expected);
        desk.reply(state.focus.expect("opened shell"), HostEvent::Ready);
        desk.cx.simulate_keystrokes("y");
        assert_eq!(shell_bytes(&mut desk, &other), b"y");
        assert_eq!(shell_bytes(&mut desk, &first), b"");
    }
}

#[gpui::test]
fn rename_from_the_picker_changes_only_the_other_machines_listed_tab(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.act(Builtin::SwitchTab);
    let row = desk.bounds("picker-tab-5").center();
    menu(&mut desk, row);
    choose(&mut desk, "Rename tab");
    assert_eq!(visible(&mut desk).desktop, other.desktop);
    desk.cx.simulate_keystrokes("ctrl-a z enter");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.driver = other;
    assert_eq!(orders(&mut desk), ("AzCD".into(), "ABCD".into()));
    assert_eq!(desk.state().tabs, 1);
    desk.catalog(|_, next| next.windows[1].layout.name = "z".into());
    assert_eq!(orders(&mut desk), ("AzCD".into(), "AzCD".into()));
}

#[gpui::test]
fn move_to_session_uses_the_other_machines_tab_and_sessions(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let expected = snapshot(&mut desk).windows[2].id;
    let row = rows(&mut desk)[1][2];
    menu(&mut desk, row);
    choose(&mut desk, "Move to session…");
    assert_eq!(visible(&mut desk).desktop, other.desktop);
    desk.cx.update(|_, cx| {
        let menu = other
            .desktop
            .read(cx)
            .overlay
            .palette
            .as_ref()
            .expect("sessions");
        assert!(
            matches!(&menu.page, Page::TabSession(SessionTabs::Marked(tabs)) if tabs == &[expected])
        );
    });
    choose(&mut desk, "Development");
    desk.cx.update(|_, cx| {
        for machine in [&desk.driver, &other] {
            let view = machine.desktop.read(cx).workspace.view();
            assert_eq!(
                matches!(view, View::Scene(services) if services.edit.is_some()),
                machine.desktop == other.desktop
            );
        }
    });
}

#[gpui::test]
fn close_reviews_the_exact_remote_tab_and_rejects_a_changed_selection(cx: &mut TestAppContext) {
    review_remote_close(cx, true, |desk, row| {
        menu(desk, row);
        choose(desk, "Close tab");
    });
}

#[gpui::test]
fn row_close_button_reviews_the_unopened_tab(cx: &mut TestAppContext) {
    for icons in [true, false] {
        review_remote_close(cx, icons, |desk, row| {
            let button = point(desk.bounds("tab-close").center().x, row.y);
            desk.grab(button);
            assert_eq!(visible(desk).desktop, desk.driver.desktop);
            assert!(desk.cx.debug_bounds("close-review").is_none());
            desk.release(button, Modifiers::none());
        });
    }
}

#[gpui::test]
fn row_close_middle_click_reviews_the_unopened_sidebar_tab(cx: &mut TestAppContext) {
    review_remote_close(cx, true, middle_click);
}

#[gpui::test]
fn row_close_middle_click_reviews_the_unopened_picker_tab(cx: &mut TestAppContext) {
    review_remote_close(cx, false, |desk, _| {
        desk.act(Builtin::SwitchTab);
        let target = desk.bounds("picker-tab-5").center();
        middle_click(desk, target);
    });
}

fn middle_click(desk: &mut Workspace, row: Point<Pixels>) {
    desk.cx
        .simulate_mouse_down(row, MouseButton::Middle, Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(
        visible(desk).desktop,
        desk.driver.desktop,
        "a press must keep the current machine"
    );
    assert!(
        desk.cx.debug_bounds("close-review").is_none(),
        "wait for release before review"
    );
    desk.cx
        .simulate_mouse_up(row, MouseButton::Middle, Modifiers::none());
    desk.refresh(REFRESH);
}

fn review_remote_close(
    cx: &mut TestAppContext,
    icons: bool,
    close: impl Fn(&mut Workspace, Point<Pixels>),
) {
    for changed in [false, true] {
        let (mut desk, other) = pair_with_icons(cx, icons);
        desk.cx.update(|_, cx| {
            other.desktop.update(cx, |app, _| {
                app.settings.config.workspace.close_confirmation =
                    kade_config::CloseConfirmation::Always;
            });
        });
        let row = rows(&mut desk)[1][1];
        close(&mut desk, row);
        assert_eq!(
            visible(&mut desk).desktop,
            desk.driver.desktop,
            "review should not switch machines"
        );
        desk.bounds("close-review");
        let first = mem::replace(&mut desk.driver, other);
        assert_eq!(desk.state().tabs, 1, "the requested tab must stay unopened");
        if changed {
            desk.catalog(|_, next| drop(next.windows.remove(1)));
        }

        let other = mem::replace(&mut desk.driver, first);
        let rx = watch_commands(&mut desk, &other);
        let confirm = desk.bounds("close-review-confirm").center();
        desk.cx.simulate_click(confirm, Modifiers::none());
        desk.refresh(REFRESH);
        assert!(
            desk.cx.debug_bounds("close-review").is_none(),
            "confirmation should dismiss the review"
        );
        assert_eq!(
            rx.try_recv().ok(),
            (!changed).then(|| other.desktop.entity_id()),
            "only an unchanged tab on the second machine can close"
        );
        assert_eq!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Empty),
            "no second machine can receive a close"
        );
        desk.cx.update(|_, cx| {
            let message = desk.driver.desktop.read(cx).feedback.current_message();
            if changed {
                assert!(
                    message.is_some_and(|text| text.contains("selection changed")),
                    "a missing tab must stop the close"
                );
            } else {
                assert_eq!(message, None, "the reviewed close should succeed");
            }
        });
        type_on_first(&mut desk, &other);
        assert_eq!(
            orders(&mut desk).0,
            "ABCD",
            "the first machine must keep its tabs"
        );
    }
}

fn watch_commands(desk: &mut Workspace, other: &Driver) -> mpsc::Receiver<gpui::EntityId> {
    let (tx, rx) = mpsc::channel();
    desk.cx.update(|_, cx| {
        for machine in [other, &desk.driver] {
            let tx = tx.clone();
            let id = machine.desktop.entity_id();
            let view = &machine.desktop.read(cx).workspace;
            view.catalog()
                .input_order()
                .expect("connected machine")
                .input(&Arc::new(()), move |_| {
                    tx.send(id).expect("close request");
                    Ok(())
                })
                .expect("input before the close");
        }
    });
    rx
}

#[gpui::test]
fn canceling_a_remote_close_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.update(|_, cx| {
        other.desktop.update(cx, |app, _| {
            app.settings.config.workspace.close_confirmation =
                kade_config::CloseConfirmation::Always;
        });
    });
    let row = rows(&mut desk)[1][1];
    let rx = watch_commands(&mut desk, &other);
    middle_click(&mut desk, row);
    desk.bounds("close-review");
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn only_go_to_pane_follows_the_remote_program(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let first = mem::replace(&mut desk.driver, other);
    super::super::close::foreground(&mut desk, "nvim");
    let other = mem::replace(&mut desk.driver, first);
    let row = rows(&mut desk)[1][0];
    middle_click(&mut desk, row);
    assert_eq!(visible(&mut desk).desktop, desk.driver.desktop);
    desk.cx.simulate_accessibility_activation();
    let labels = accessible_labels(&mut desk, true);
    assert!(labels.iter().any(|label| label == "Go to nvim pane"));
    let go = desk.bounds("close-review-pane-0").center();
    desk.cx.simulate_click(go, Modifiers::none());
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    assert_eq!(visible(&mut desk).desktop, other.desktop);
    desk.cx.simulate_keystrokes("x");
    assert_eq!(shell_bytes(&mut desk, &other), b"x");
}

#[gpui::test]
fn closing_an_idle_remote_tab_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let row = rows(&mut desk)[1][1];
    let rx = watch_commands(&mut desk, &other);
    let button = point(desk.bounds("tab-close").center().x, row.y);
    desk.cx.simulate_click(button, Modifiers::none());
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    assert_eq!(rx.try_recv(), Ok(other.desktop.entity_id()));
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn row_close_without_confirmation_uses_only_the_local_machine(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            app.settings.config.workspace.close_confirmation =
                kade_config::CloseConfirmation::Never;
        });
    });
    let row = rows(&mut desk)[0][1];
    let rx = watch_commands(&mut desk, &other);
    middle_click(&mut desk, row);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    assert_eq!(rx.try_recv(), Ok(desk.driver.desktop.entity_id()));
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(desk.state().tabs, 1);
}

#[gpui::test]
fn row_close_controls_identify_the_tab_and_leave_the_menu_clear(cx: &mut TestAppContext) {
    for icons in [true, false] {
        let (mut desk, _) = pair_with_icons(cx, icons);
        desk.cx.simulate_accessibility_activation();
        let tree = super::super::accessible_nodes(&mut desk, true);
        let buttons: Vec<_> = tree["nodes"]
            .as_object()
            .expect("accessibility nodes")
            .values()
            .map(|node| &node["aria"])
            .filter(|aria| aria["label"] == "Close tab B")
            .collect();
        assert_eq!(buttons.len(), 2);
        assert_ne!(buttons[0]["description"], buttons[1]["description"]);
        for button in buttons {
            assert_eq!(button["role"], "Button");
            assert!(
                button["on_action"]
                    .as_array()
                    .expect("button actions")
                    .iter()
                    .any(|action| action == "Click")
            );
        }

        let close = desk.bounds("tab-close");
        let menu = desk.bounds("tab-options");
        assert!(menu.right() < close.left() || close.right() < menu.left());
        desk.cx.simulate_click(menu.center(), Modifiers::none());
        desk.refresh(REFRESH);
        select(&mut desk, "Close tab");
    }
}

#[gpui::test]
fn row_close_cancels_without_starting_a_drag_or_opening_the_tab(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let [_, row, next, _] = rows(&mut desk)[1];
    let button = point(desk.bounds("tab-close").center().x, row.y);
    let rx = watch_commands(&mut desk, &other);
    desk.grab(button);
    desk.drag_to(row, Modifiers::none());
    assert!(!desk.cx.update(|_, cx| cx.has_active_drag()));
    desk.release(row, Modifiers::none());

    for (from, down, to, up) in [
        (row, MouseButton::Middle, next, MouseButton::Middle),
        (row, MouseButton::Middle, row, MouseButton::Left),
        (button, MouseButton::Left, button, MouseButton::Middle),
    ] {
        desk.cx.simulate_mouse_down(from, down, Modifiers::none());
        desk.refresh(REFRESH);
        desk.cx.simulate_mouse_up(to, up, Modifiers::none());
        desk.refresh(REFRESH);
        assert_eq!(visible(&mut desk).desktop, desk.driver.desktop);
        assert!(desk.cx.debug_bounds("close-review").is_none());
    }
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    type_on_first(&mut desk, &other);
    desk.cx.simulate_click(row, Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(visible(&mut desk).desktop, other.desktop);
    desk.driver = other;
    assert_eq!(desk.state().tabs, 2);
}

#[gpui::test]
fn row_close_release_cannot_close_a_replacement_row(cx: &mut TestAppContext) {
    for button in [MouseButton::Left, MouseButton::Middle] {
        let (mut desk, other) = pair(cx);
        let row = rows(&mut desk)[1][1];
        let at = if button == MouseButton::Left {
            point(desk.bounds("tab-close").center().x, row.y)
        } else {
            row
        };
        let rx = watch_commands(&mut desk, &other);
        desk.cx.simulate_mouse_down(at, button, Modifiers::none());
        desk.refresh(REFRESH);
        let first = mem::replace(&mut desk.driver, other);
        desk.catalog(|_, next| drop(next.windows.remove(1)));
        let other = mem::replace(&mut desk.driver, first);
        desk.cx.simulate_mouse_up(at, button, Modifiers::none());
        desk.refresh(REFRESH);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
        type_on_first(&mut desk, &other);
        desk.driver = other;
        assert_eq!(orders(&mut desk).0, "ACD");
    }
}

#[gpui::test]
fn row_close_stops_when_the_machine_goes_offline(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let row = rows(&mut desk)[1][0];
    let button = point(desk.bounds("tab-close").center().x, row.y);
    desk.grab(button);
    desk.cx.update(|_, cx| {
        other.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
    desk.release(button, Modifiers::none());
    desk.cx.simulate_accessibility_activation();
    let labels = accessible_labels(&mut desk, true);
    assert_eq!(
        labels.iter().filter(|name| *name == "Close tab A").count(),
        1
    );
    middle_click(&mut desk, row);
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn a_removed_tab_rejects_each_action_on_the_selected_host(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let target = snapshot(&mut desk).windows[1].id;
    let first = mem::replace(&mut desk.driver, other);
    desk.catalog(|_, next| drop(next.windows.remove(1)));
    let other = mem::replace(&mut desk.driver, first);
    let host = HostViewId::of(&other.desktop);
    let outcomes = desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            [
                TabAction::Rename,
                TabAction::MoveToSession,
                TabAction::Mark(TabMark::Mute),
                TabAction::Close,
            ]
            .map(|action| {
                app.feedback.dismiss();
                let ran = app.try_run(
                    &Command::OtherHostTab {
                        host,
                        target,
                        action,
                    },
                    w,
                    cx,
                );
                (ran, app.feedback.current_message().is_some())
            })
        })
    });
    assert_eq!(outcomes, [(false, true); 4]);
    assert_eq!(orders(&mut desk).0, "ABCD");
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn a_session_menu_cannot_report_success_after_the_host_closes(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let target = snapshot(&mut desk).catalog.sessions[0].id;
    let host = HostViewId::of(&other.desktop);
    desk.cx.update(|w, cx| {
        other.desktop.update(cx, |app, cx| {
            app.machines
                .disconnect_host(&mut app.workspace, &mut app.input, w, cx);
        });
        desk.driver.desktop.update(cx, |app, cx| {
            let command = Command::OtherHostSession {
                host,
                target,
                action: SessionMenuAction::Rename,
            };
            assert!(!app.try_run(&command, w, cx));
            assert!(app.feedback.current_message().is_some());
        });
    });
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn a_disconnected_menu_target_cannot_fall_back_to_the_matching_local_tab(cx: &mut TestAppContext) {
    for removed in [false, true] {
        let (mut desk, other) = pair(cx);
        let target = snapshot(&mut desk).windows[1].id;
        let row = rows(&mut desk)[1][1];
        menu(&mut desk, row);
        select(&mut desk, "Mute tab");
        desk.cx.update(|w, cx| {
            other.desktop.update(cx, |app, cx| {
                if removed {
                    app.machines
                        .disconnect_host(&mut app.workspace, &mut app.input, w, cx);
                } else {
                    app.update_event(Event::CatalogUnavailable, cx);
                }
                cx.notify();
            });
        });
        desk.refresh(REFRESH);
        desk.cx.simulate_keystrokes("enter escape");
        desk.refresh(REFRESH);
        assert_eq!(desk.state().tabs, 1);
        desk.cx.update(|_, cx| {
            for machine in [&desk.driver, &other] {
                assert!(!machine.desktop.read(cx).workspace.marks(target).muted);
            }
        });
        type_on_first(&mut desk, &other);
    }
}

#[gpui::test]
fn the_menu_keeps_its_target_if_the_front_catalog_disconnects(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let target = snapshot(&mut desk).windows[1].id;
    let row = rows(&mut desk)[1][1];
    menu(&mut desk, row);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
    choose(&mut desk, "Mute tab");
    desk.cx.update(|_, cx| {
        assert!(other.desktop.read(cx).workspace.marks(target).muted);
        assert!(!desk.driver.desktop.read(cx).workspace.marks(target).muted);
    });
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn dragging_on_the_second_machine_does_not_edit_the_first(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let list = rows(&mut desk);
    drag(&mut desk, list[1][1], list[1][3]);
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.machines.is_visible_host(cx));
        });
    });
    desk.driver = other;
    assert_eq!(orders(&mut desk).0, "ACDB");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "ACDB");
}

fn other_session_header(desk: &mut Workspace) -> Point<Pixels> {
    desk.cx.update(|_, cx| {
        let rows: Vec<_> = (0..)
            .map_while(|index| desk.driver.sidebar_row(index, cx))
            .collect();
        rows[rows.len() / 2 + 1].center()
    })
}

#[gpui::test]
fn dismissing_a_remote_session_menu_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let header = other_session_header(&mut desk);
    menu(&mut desk, header);
    select(&mut desk, "Rename session…");
    assert_eq!(visible(&mut desk).desktop, desk.driver.desktop);
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn canceling_a_remote_session_close_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.update(|_, cx| {
        other.desktop.update(cx, |app, _| {
            app.settings.config.workspace.close_confirmation =
                kade_config::CloseConfirmation::Always;
        });
    });
    let header = other_session_header(&mut desk);
    menu(&mut desk, header);
    choose(&mut desk, "Close session");
    desk.bounds("close-review");
    assert_eq!(visible(&mut desk).desktop, desk.driver.desktop);
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    type_on_first(&mut desk, &other);
}

#[gpui::test]
fn a_remote_session_rename_opens_only_on_selection(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let header = other_session_header(&mut desk);
    menu(&mut desk, header);
    assert_eq!(visible(&mut desk).desktop, desk.driver.desktop);
    choose(&mut desk, "Rename session…");
    assert_eq!(visible(&mut desk).desktop, other.desktop);
    desk.cx.update(|_, cx| {
        assert!(desk.driver.desktop.read(cx).overlay.palette.is_none());
        assert!(other.desktop.read(cx).overlay.palette.is_some());
    });
}

#[gpui::test]
fn dropping_a_listed_tab_on_a_session_uses_its_machine(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let list = rows(&mut desk);
    let header = other_session_header(&mut desk);
    let editing = |desk: &mut Workspace, machine: &Driver| {
        desk.cx.update(|_, cx| {
            let view = machine.desktop.read(cx).workspace.view();
            matches!(view, View::Scene(services) if services.edit.is_some())
        })
    };
    let first = desk.driver.clone();
    drag(&mut desk, list[0][1], header);
    assert!(!editing(&mut desk, &first));
    assert!(!editing(&mut desk, &other));
    drag(&mut desk, list[1][1], header);
    assert!(!editing(&mut desk, &first));
    assert!(editing(&mut desk, &other));
    assert_eq!(desk.state().tabs, 1);
}

fn reject_session_edit(desk: &mut Workspace, machine: &Driver) {
    desk.cx.update(|_, cx| {
        machine.desktop.update(cx, |app, cx| {
            let edit = app
                .workspace
                .take_scene_edit()
                .expect("submitted session edit");
            app.update_event(Event::CatalogRejected(edit, refused("Session changed")), cx);
        });
    });
    desk.refresh(REFRESH);
}

fn check_background_refusal(desk: &mut Workspace, other: &Driver) {
    let host = accessible_labels(desk, true)
        .into_iter()
        .find(|label| label.starts_with("2 · "))
        .expect("second machine");
    reject_session_edit(desk, other);
    let labels = accessible_labels(desk, true);
    let expected = format!("{host} · Session changed");
    assert_eq!(
        labels.iter().filter(|label| **label == expected).count(),
        1,
        "{labels:?}"
    );
    desk.cx.update(|_, cx| {
        assert!(
            other.desktop.read(cx).overlay.palette.is_none(),
            "a background refusal must not open a hidden picker"
        );
    });
    type_on_first(desk, other);
    desk.refresh(Duration::from_secs(6));
    assert!(
        !accessible_labels(desk, true)
            .iter()
            .any(|label| label.contains("Session changed")),
        "the same refusal appeared twice"
    );
}

#[gpui::test]
fn a_refused_drop_on_another_machines_session_keeps_the_typing_shell(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    let row = rows(&mut desk)[1][1];
    let header = other_session_header(&mut desk);
    drag(&mut desk, row, header);
    check_background_refusal(&mut desk, &other);
}

#[gpui::test]
fn a_refused_session_menu_action_identifies_the_machine_without_opening_its_picker(
    cx: &mut TestAppContext,
) {
    let (mut desk, other) = pair(cx);
    desk.cx.simulate_accessibility_activation();
    let first = mem::replace(&mut desk.driver, other);
    let target = test_session("Empty");
    desk.catalog(|_, next| {
        for name in ["Empty", "Other"] {
            next.catalog.sessions.push(SessionView {
                id: test_session(name),
                name: name.into(),
            });
        }
    });
    let other = mem::replace(&mut desk.driver, first);
    for action in [
        SessionMenuAction::Earlier,
        SessionMenuAction::Later,
        SessionMenuAction::Remove,
    ] {
        desk.cx.update(|w, cx| {
            desk.driver.desktop.update(cx, |app, cx| {
                let command = Command::OtherHostSession {
                    host: HostViewId::of(&other.desktop),
                    target,
                    action,
                };
                assert!(app.try_run(&command, w, cx));
            });
        });
        check_background_refusal(&mut desk, &other);
    }
}

#[gpui::test]
fn a_refused_session_edit_on_the_current_machine_still_opens_the_picker(cx: &mut TestAppContext) {
    let (mut desk, _other) = pair(cx);
    let first = desk.driver.clone();
    let row = rows(&mut desk)[0][1];
    let header = desk
        .cx
        .update(|_, cx| first.sidebar_row(1, cx).unwrap().center());
    drag(&mut desk, row, header);
    reject_session_edit(&mut desk, &first);
    desk.cx.update(|_, cx| {
        let app = first.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().expect("visible picker");
        assert_eq!(palette.notice.as_deref(), Some("Session changed"));
        assert_eq!(app.feedback.current_message(), None);
    });
}

#[gpui::test]
fn the_sidebar_filter_disables_reordering_on_both_machines(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let field = desk.bounds("filter-sidebar");
    let query = desk
        .cx
        .update(|_, cx| desk.driver.desktop.read(cx).workspace.host_display_name());
    desk.cx.simulate_click(field.center(), Modifiers::none());
    desk.cx.simulate_input(&query);
    desk.refresh(REFRESH);
    desk.bounds("sidebar-filter-query");
    let list = rows(&mut desk);
    for machine in list {
        drag(&mut desk, machine[1], machine[3]);
    }
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.driver = other;
    assert_eq!(orders(&mut desk).0, "ABCD");
}

#[gpui::test]
fn a_drag_cannot_cross_machines_even_when_tab_ids_match(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    let list = rows(&mut desk);
    let first_end = list[0][3];
    drag(&mut desk, list[1][1], first_end);
    drag(&mut desk, list[0][1], list[1][3]);
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.driver = other;
    assert_eq!(orders(&mut desk).0, "ABCD");
}

#[gpui::test]
fn the_picker_menu_stays_in_front_and_mutes_the_other_machines_tab(cx: &mut TestAppContext) {
    cx.platform().set_platform_info(gpui::PlatformInfo {
        os: gpui::OperatingSystem::Linux,
        target: gpui::PlatformTarget::Native,
    });
    let (mut desk, other) = pair(cx);
    let expected = snapshot(&mut desk).windows[1].id;
    #[cfg(target_os = "macos")]
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            app.input.shortcuts =
                shortcuts::configured(r#"bindings = { ["alt+shift+w"] = "window.find" }"#)
                    .expect("Linux picker binding");
        });
    });
    desk.cx.simulate_keystrokes("alt-shift-w");
    desk.refresh(REFRESH);
    let row = desk.bounds("picker-tab-5").center();
    menu(&mut desk, row);
    assert_eq!(
        visible(&mut desk).desktop,
        desk.driver.desktop,
        "menu switched machines"
    );
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let menu = app.overlay.palette.as_ref().expect("tab menu");
        assert!(matches!(menu.page, Page::TabActions { .. }));
    });
    choose(&mut desk, "Mute tab");
    type_on_first(&mut desk, &other);
    desk.cx.update(|_, cx| {
        assert!(other.desktop.read(cx).workspace.marks(expected).muted);
        assert!(!desk.driver.desktop.read(cx).workspace.marks(expected).muted);
    });
}

#[gpui::test]
fn the_picker_tracks_remote_moves_and_rejects_cross_machine_drops(cx: &mut TestAppContext) {
    let (mut desk, other) = pair(cx);
    desk.act(Builtin::SwitchTab);
    let local = desk.bounds("picker-tab-1").center();
    let start = desk.bounds("picker-tab-5").center();
    let end = desk.bounds("picker-tab-7").center();
    drag(&mut desk, local, end);
    drag(&mut desk, start, local);
    drag(&mut desk, start, end);
    assert_eq!(orders(&mut desk).0, "ABCD");
    let first = mem::replace(&mut desk.driver, other);
    assert_eq!(orders(&mut desk).0, "ACDB");
    confirm_move(&mut desk);
    let second = mem::replace(&mut desk.driver, first);
    desk.refresh(REFRESH);
    drag(&mut desk, end, start);
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.driver = second;
    assert_eq!(orders(&mut desk).0, "ABCD");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "ABCD");
    assert_eq!(desk.state().tabs, 1);
}
