mod hosts;

use super::{Builtin, Event, HostEvent, REFRESH, Workspace, WorkspaceSnapshot};
use crate::actions::{Command, OtherTabs};
use crate::session::{NEXT_BOOT, refused};
use crate::workspace::TabEdit;
use gpui::{Modifiers, TestAppContext, point, px};
use kade_protocol::WindowId;
use kade_protocol::api::catalog::CatalogVersion;
use std::sync::Arc;

fn four_tabs(cx: &mut TestAppContext) -> Workspace {
    let mut desk = Workspace::open(cx);
    let first = desk.state().tab;
    for _ in 1..4 {
        desk.act(Builtin::NewTab);
        let pane = desk.state().focus.expect("new tab has a focused pane");
        desk.reply(pane, HostEvent::Ready);
    }
    desk.catalog(|_, snapshot| {
        for (tab, name) in snapshot.windows.iter_mut().zip(["A", "B", "C", "D"]) {
            tab.focus.is_active = tab.id == first;
            tab.layout.name = name.into();
            tab.layout.automatic_name = false;
        }
    });
    assert_eq!(desk.state().tab, first, "the host selected A");
    desk
}

fn open(desk: &mut Workspace, tab: WindowId) {
    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.try_run(&Command::OpenTab(tab), w, cx), "tab exists");
        });
    });
    desk.refresh(REFRESH);
}

fn orders(desk: &mut Workspace) -> (String, String) {
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let view = &app.workspace;
        let listed = view.listed_tabs(&app.settings, view.preferences().session_scope);
        let visible = listed.iter().map(|tab| tab.label).collect();
        let hosted = view
            .catalog()
            .entries()
            .map(|tab| tab.layout.name.as_str())
            .collect();
        (visible, hosted)
    })
}

fn confirm_move(desk: &mut Workspace) {
    desk.cx.update(|_, cx| {
        desk.driver
            .confirm_move(cx)
            .expect("valid move on the host");
    });
    desk.refresh(REFRESH);
}

#[gpui::test]
fn two_later_presses_move_the_same_tab_twice_before_the_host_replies(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let first = desk.state();
    let initial = desk.bounds("tab-options").center().y;
    desk.act(Builtin::MoveTabLater);
    let one = orders(&mut desk);
    let middle = desk.bounds("tab-options").center().y;
    desk.act(Builtin::MoveTabLater);
    let two = orders(&mut desk);
    let final_row = desk.bounds("tab-options").center().y;
    assert_eq!([one.0.as_str(), two.0.as_str()], ["BACD", "BCAD"]);
    assert_eq!([one.1.as_str(), two.1.as_str()], ["ABCD", "ABCD"]);
    assert!(initial < middle && middle < final_row);
    for hosted in ["BACD", "BCAD"] {
        confirm_move(&mut desk);
        assert_eq!(orders(&mut desk), ("BCAD".into(), hosted.into()));
        assert_eq!(desk.bounds("tab-options").center().y, final_row);
        let state = desk.state();
        assert_eq!(
            (state.tab, state.focus, state.index),
            (first.tab, first.focus, 2)
        );
    }
}

fn hold_reply(desk: &mut Workspace) -> Arc<TabEdit> {
    desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .update(cx, |app, _| app.workspace.hold_tab_reply())
    })
}

fn reply(desk: &mut Workspace, edit: &Arc<TabEdit>, result: kade_client::Result<()>) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.workspace
                .finish_tab_edit(&mut app.feedback, edit, result);
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
}

fn revision(desk: &mut Workspace, edit: &Arc<TabEdit>, version: Option<CatalogVersion>) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::TabRevision(Arc::clone(edit), version), cx);
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
}

fn reverse_on_host(desk: &mut Workspace) -> WorkspaceSnapshot {
    let mut host = snapshot(desk);
    let first = host.windows[0].id;
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            assert!(
                app.workspace.take_scene_move(&mut host.windows),
                "the host received a move"
            );
        });
    });
    assert_eq!(host.windows[1].id, first, "the host moved A after B");
    host.windows.swap(0, 1);
    host.catalog.version.revision += 2;
    host
}

#[gpui::test]
fn a_confirmed_move_reversed_before_the_next_catalog_releases_the_preview(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let first = desk.state();
    let row = desk.bounds("tab-options").center().y;
    desk.act(Builtin::MoveTabLater);
    let edit = hold_reply(&mut desk);
    let host = reverse_on_host(&mut desk);
    reply(&mut desk, &edit, Ok(()));
    assert_eq!(orders(&mut desk), ("BACD".into(), "ABCD".into()));
    assert!(desk.bounds("tab-options").center().y > row);
    let latest = host.catalog.version;
    desk.catalog(|_, next| *next = host);
    revision(&mut desk, &edit, Some(latest));
    assert_eq!(orders(&mut desk), ("ABCD".into(), "ABCD".into()));
    assert_eq!(desk.bounds("tab-options").center().y, row);
    assert_eq!(desk.state().tab, first.tab);
    assert_eq!(desk.state().focus, first.focus);
    desk.act(Builtin::MoveTabLater);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BACD".into()));
}

#[gpui::test]
fn a_reversal_before_the_reply_keeps_the_next_destination_and_name(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::MoveTabLater);
    let first = hold_reply(&mut desk);
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::RenameTab);
    desk.cx.simulate_keystrokes("ctrl-a z enter");
    desk.refresh(REFRESH);
    let host = reverse_on_host(&mut desk);
    let latest = host.catalog.version;
    desk.catalog(|_, next| *next = host);
    assert_eq!(orders(&mut desk), ("BCzD".into(), "ABCD".into()));
    reply(&mut desk, &first, Ok(()));
    revision(&mut desk, &first, Some(latest));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BCzD".into(), "BCAD".into()));
    desk.catalog(|_, next| next.windows[2].layout.name = "z".into());
    assert_eq!(orders(&mut desk), ("BCzD".into(), "BCzD".into()));
}

#[gpui::test]
fn a_rename_reversed_on_the_host_releases_a_queued_move(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::RenameTab);
    desk.cx.simulate_keystrokes("ctrl-a z enter");
    desk.refresh(REFRESH);
    let rename = hold_reply(&mut desk);
    desk.act(Builtin::MoveTabLater);
    reply(&mut desk, &rename, Ok(()));
    desk.catalog(|_, next| next.catalog.version.revision += 1);
    assert_eq!(orders(&mut desk), ("BzCD".into(), "ABCD".into()));
    let latest = snapshot(&mut desk).catalog.version;
    revision(&mut desk, &rename, Some(latest));
    assert_eq!(orders(&mut desk), ("BACD".into(), "ABCD".into()));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BACD".into()));
}

#[gpui::test]
fn a_revision_ahead_of_the_catalog_keeps_the_queued_reverse(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::MoveTabLater);
    let first = hold_reply(&mut desk);
    desk.act(Builtin::MoveTabEarlier);
    reply(&mut desk, &first, Ok(()));
    desk.catalog(|_, next| next.windows[3].layout.name = "X".into());
    let mut after = snapshot(&mut desk).catalog.version;
    after.revision += 3;
    revision(&mut desk, &first, Some(after));
    desk.catalog(|_, next| next.windows[3].layout.name = "Y".into());
    assert_eq!(orders(&mut desk), ("ABCY".into(), "ABCY".into()));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("ABCY".into(), "BACY".into()));
    desk.cx.update(|_, cx| {
        desk.driver
            .confirm_move(cx)
            .expect_err("the matching order predates the checked host revision");
    });
    desk.catalog(|_, next| next.windows[3].layout.name = "D".into());
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("ABCD".into(), "ABCD".into()));
}

#[gpui::test]
fn a_late_revision_cannot_settle_a_new_move_of_the_same_tab(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::MoveTabLater);
    let old = hold_reply(&mut desk);
    let host = reverse_on_host(&mut desk);
    let first = host.catalog.version;
    reply(&mut desk, &old, Ok(()));
    desk.catalog(|_, next| *next = host);
    revision(&mut desk, &old, Some(first));
    desk.act(Builtin::MoveTabLater);
    let current = hold_reply(&mut desk);
    let host = reverse_on_host(&mut desk);
    let version = host.catalog.version;
    reply(&mut desk, &current, Ok(()));
    desk.catalog(|_, next| *next = host);
    revision(&mut desk, &old, Some(version));
    revision(&mut desk, &old, None);
    reply(&mut desk, &old, Err(refused("late refusal")));
    assert_eq!(orders(&mut desk), ("BACD".into(), "ABCD".into()));
    revision(&mut desk, &current, Some(version));
    assert_eq!(orders(&mut desk), ("ABCD".into(), "ABCD".into()));
}

#[gpui::test]
fn a_failed_revision_check_cancels_dependents_and_allows_a_new_move(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let before = snapshot(&mut desk).catalog.version;
    for bad in [
        None,
        Some(before),
        Some(CatalogVersion {
            epoch: NEXT_BOOT,
            revision: u64::MAX,
        }),
    ] {
        desk.act(Builtin::MoveTabLater);
        let first = hold_reply(&mut desk);
        desk.act(Builtin::MoveTabLater);
        let host = reverse_on_host(&mut desk);
        reply(&mut desk, &first, Ok(()));
        desk.catalog(|_, next| *next = host);
        revision(&mut desk, &first, bad);
        assert_eq!(orders(&mut desk), ("ABCD".into(), "ABCD".into()));
    }
    desk.act(Builtin::MoveTabLater);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BACD".into()));
}

#[gpui::test]
fn a_confirmed_move_does_not_hide_a_later_insert_before_the_reply(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let third = snapshot(&mut desk).windows.remove(2);
    desk.catalog(|_, next| {
        next.windows.remove(2);
    });
    desk.act(Builtin::MoveTabLater);
    let wait = hold_reply(&mut desk);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).0, "BAD");
    desk.catalog(|_, next| next.windows.insert(1, third));
    assert_eq!(orders(&mut desk), ("BCAD".into(), "BCAD".into()));
    desk.act(Builtin::MoveTabEarlier);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BCAD".into()));
    desk.cx.update(|_, cx| {
        desk.driver
            .confirm_move(cx)
            .expect_err("still waiting for the reply");
    });
    reply(&mut desk, &wait, Ok(()));
    reply(&mut desk, &wait, Err(refused("duplicate")));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "BACD");
}

#[gpui::test]
fn a_refusal_keeps_the_new_selection_and_cancels_dependent_moves(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let other = desk
        .cx
        .update(|_, cx| desk.driver.desktop.read(cx).workspace.tabs()[2].id);
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::MoveTabLater);
    let first = hold_reply(&mut desk);
    open(&mut desk, other);
    assert_eq!(orders(&mut desk).0, "BCAD");
    let selected = desk.state();
    reply(&mut desk, &first, Err(refused("denied")));
    assert_eq!(orders(&mut desk).0, "ABCD");
    assert_eq!(desk.state().tab, other);
    assert_eq!(desk.state().focus, selected.focus);
    assert_eq!(desk.state().index, 2);
    desk.act(Builtin::MoveTabLater);
    reply(&mut desk, &first, Err(refused("denied")));
    assert_eq!(orders(&mut desk).0, "ABDC");
}

#[gpui::test]
fn an_unrelated_catalog_keeps_a_move_and_its_reverse(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::MoveTabEarlier);
    desk.catalog(|_, next| next.windows[3].layout.name = "X".into());
    assert_eq!(orders(&mut desk).0, "ABCX");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("ABCX".into(), "BACX".into()));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("ABCX".into(), "ABCX".into()));
}

fn transfer_third_tab(desk: &mut Workspace) {
    desk.catalog(|_, next| {
        let scope = Some(next.catalog.sessions[0].id);
        let target = &mut next.windows[2];
        target.session = scope;
        target.focus.is_active = true;
        for pane in &mut next.catalog.terminals {
            if target.layout.blocks.contains(&pane.block_id) {
                pane.session = scope;
            }
        }
    });
}

#[gpui::test]
fn a_queued_move_cannot_follow_its_target_into_another_session(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::MoveTabLater);
    transfer_third_tab(&mut desk);
    assert_eq!(orders(&mut desk).0, "BACD");
    desk.catalog(|_, next| {
        next.windows[2].session = None;
        next.windows[2].focus.is_active = false;
        for pane in &mut next.catalog.terminals {
            pane.session = None;
        }
    });
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BACD".into()));
}

#[gpui::test]
fn a_queued_rename_cannot_follow_a_tab_into_another_session(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let third = snapshot(&mut desk).windows[2].id;
    desk.act(Builtin::MoveTabLater);
    open(&mut desk, third);
    desk.act(Builtin::RenameTab);
    desk.cx.simulate_keystrokes("ctrl-a z enter");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk).0, "BAzD");
    transfer_third_tab(&mut desk);
    assert_eq!(orders(&mut desk).0, "BACD");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BACD".into()));
}

#[gpui::test]
fn a_rename_stays_visible_during_a_move_and_rolls_back_on_refusal(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let first = desk.state();
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::RenameTab);
    desk.cx.simulate_keystrokes("ctrl-a z enter");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk), ("BzCD".into(), "ABCD".into()));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BzCD".into(), "BACD".into()));
    let rename = hold_reply(&mut desk);
    reply(&mut desk, &rename, Err(refused("denied")));
    assert_eq!(orders(&mut desk).0, "BACD");
    assert_eq!(desk.state().focus, first.focus);
}

fn snapshot(desk: &mut Workspace) -> WorkspaceSnapshot {
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        WorkspaceSnapshot::clone(
            app.workspace
                .catalog()
                .workspace()
                .expect("connected scene"),
        )
    })
}

fn listed_tabs(cx: &mut TestAppContext) -> Workspace {
    let mut owner = four_tabs(cx);
    let published = snapshot(&mut owner);
    let mut desk = Workspace::with_settings(cx, "return {workspace={close_confirmation='always'}}");
    desk.catalog(|_, next| *next = published);
    assert_eq!(desk.state().tabs, 1, "one attached terminal");
    assert_eq!(orders(&mut desk).0, "ABCD", "four listed tabs");
    desk
}

#[gpui::test]
fn exiting_the_only_attached_shell_keeps_other_listed_tabs_available(cx: &mut TestAppContext) {
    let published = snapshot(&mut four_tabs(cx));
    let next = published.windows[1].id;
    let mut desk = Workspace::with_settings(cx, "return {workspace={last_tab_action='close'}}");
    desk.catalog(|_, catalog| *catalog = published);
    let pane = desk.state().focus.expect("only open terminal");
    assert_eq!(desk.state().tabs, 1);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.remove_exited_pane(pane, cx);
        });
    });
    desk.refresh(REFRESH);
    desk.catalog(|_, catalog| {
        let old = catalog.windows.remove(0);
        catalog
            .catalog
            .terminals
            .retain(|terminal| !old.layout.blocks.contains(&terminal.block_id));
        catalog.windows[0].focus.is_active = true;
    });
    assert_eq!(desk.state().tab, next);
    assert_eq!(desk.state().tabs, 1);
}

#[gpui::test]
fn a_listed_tab_can_be_renamed_without_opening_its_terminal(cx: &mut TestAppContext) {
    let mut desk = listed_tabs(cx);
    let target = snapshot(&mut desk).windows[2].id;
    let active = desk.state();
    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.try_run(&Command::OpenTabRename(target), w, cx));
        });
    });
    desk.cx.simulate_keystrokes("ctrl-a z enter");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk), ("ABzD".into(), "ABCD".into()));
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(desk.state().focus, active.focus);
    let rename = hold_reply(&mut desk);
    reply(&mut desk, &rename, Err(refused("denied")));
    assert_eq!(orders(&mut desk).0, "ABCD");
}

#[gpui::test]
fn a_listed_tab_accepts_a_move_to_a_session_and_rejects_a_stale_menu(cx: &mut TestAppContext) {
    use crate::actions::SessionTabs;

    let mut desk = listed_tabs(cx);
    let host = snapshot(&mut desk);
    let third = host.windows[2].id;
    let selection = SessionTabs::Marked(vec![third]);
    let command = Command::AssignTabSession(selection, Some(host.catalog.sessions[0].id));
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.can_run(&command, w));
        assert!(app.can_run(&Command::CloseListedTab(third), w));
    });
    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
            for stale in [
                command,
                Command::CloseListedTab(third),
                Command::OpenTabRename(third),
                Command::SetTabName(third, Some("Lost".into())),
            ] {
                assert!(!app.try_run(&stale, w, cx));
            }
        });
    });
    assert_eq!(desk.state().tabs, 1);
}

#[gpui::test]
fn closing_other_listed_tabs_reviews_only_the_current_session(cx: &mut TestAppContext) {
    let mut desk = listed_tabs(cx);
    transfer_third_tab(&mut desk);
    desk.act(Builtin::CloseOtherTabs);
    desk.bounds("close-review");
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(orders(&mut desk).0, "ABCD");
    let host = snapshot(&mut desk);
    desk.cx.update(|_, cx| {
        let view = &desk.driver.desktop.read(cx).workspace;
        let targets: Vec<_> = view.sibling_tabs(OtherTabs::All).collect();
        assert_eq!(targets, [host.windows[1].id, host.windows[3].id]);
    });
}

#[gpui::test]
fn the_overview_moves_and_reviews_listed_tabs_without_opening_their_terminals(
    cx: &mut TestAppContext,
) {
    let mut desk = listed_tabs(cx);
    let active = desk.state().focus;
    desk.act(Builtin::TabOverview);
    desk.bounds("overview-mark-3");
    desk.cx
        .simulate_keystrokes("right space right space alt-right");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk).0, "ADBC");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "ADBC");
    desk.cx.simulate_keystrokes("delete");
    desk.refresh(REFRESH);
    desk.bounds("close-review");
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    desk.bounds("overview-remove");
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(desk.state().focus, active);
}

#[gpui::test]
fn the_picker_starts_on_the_active_tab_after_an_unopened_tab_moves_ahead(cx: &mut TestAppContext) {
    let mut desk = listed_tabs(cx);
    let active = desk.state();
    desk.catalog(|_, snapshot| snapshot.windows.rotate_left(1));
    assert_eq!(orders(&mut desk).0, "BCDA");
    desk.act(Builtin::SwitchTab);
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(REFRESH);
    assert_eq!(desk.state().tab, active.tab);
    assert_eq!(desk.state().focus, active.focus);
    assert_eq!(desk.state().tabs, 1);
}

#[gpui::test]
fn the_picker_reorders_two_unopened_tabs_without_attaching_a_terminal(cx: &mut TestAppContext) {
    let mut desk = listed_tabs(cx);
    let active = desk.state();
    desk.act(Builtin::SwitchTab);
    let center = desk
        .cx
        .update(|window, _| window.viewport_size().width / 2.);
    let row = |index: f32| point(center, px(34_f32.mul_add(index, 116.)));
    let start = row(1.);
    let end = row(3.);
    desk.grab(start);
    desk.drag_to(start + point(px(18.), px(0.)), Modifiers::none());
    desk.drag_to(end, Modifiers::none());
    desk.release(end, Modifiers::none());
    assert_eq!(orders(&mut desk).0, "ACDB");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "ACDB");
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(desk.state().focus, active.focus);
}

#[gpui::test]
fn dropping_one_listed_tab_on_another_keeps_the_active_terminal(cx: &mut TestAppContext) {
    let mut desk = listed_tabs(cx);
    let active = desk.state().focus;
    let current = desk.bounds("tab-options").center();
    let (start, end) = desk.cx.update(|_, cx| {
        let mut rows = (0..).map_while(|index| desk.driver.sidebar_row(index, cx));
        rows.find(|bounds| bounds.contains(&current)).unwrap();
        (rows.next().unwrap().center(), rows.nth(1).unwrap().center())
    });
    desk.grab(start);
    desk.drag_to(start + point(px(18.), px(0.)), Modifiers::none());
    desk.drag_to(end, Modifiers::none());
    desk.release(end, Modifiers::none());
    assert_eq!(orders(&mut desk).0, "ACDB");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "ACDB");
    assert_eq!(desk.state().focus, active);
    assert_eq!(desk.state().tabs, 1);
}

#[gpui::test]
fn later_uses_the_next_hosted_tab_even_if_its_screen_has_never_opened(cx: &mut TestAppContext) {
    let mut owner = four_tabs(cx);
    let published = snapshot(&mut owner);
    let mut desk = Workspace::open(cx);
    desk.catalog(|_, next| *next = published);
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::MoveTabLater);
    assert_eq!(orders(&mut desk).0, "BCAD");
    confirm_move(&mut desk);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "BCAD");
    assert_eq!(desk.state().tabs, 1);
    assert_eq!(orders(&mut owner).0, "ABCD");
}

#[gpui::test]
fn a_lost_connection_drops_pending_moves_and_rejects_stale_commands(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let host = snapshot(&mut desk);
    desk.act(Builtin::MoveTabLater);
    let old = hold_reply(&mut desk);
    desk.act(Builtin::MoveTabLater);
    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
            let later = Command::from(Builtin::MoveTabLater);
            assert!(!app.can_run(&later, w));
            assert!(!app.try_run(&later, w, cx));
        });
    });
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.catalog(|_, next| *next = host);
    desk.act(Builtin::MoveTabLater);
    reply(&mut desk, &old, Err(refused("denied")));
    assert_eq!(orders(&mut desk).0, "BACD");
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "BACD");
}

#[gpui::test]
fn a_host_restart_cancels_moves_even_if_tab_ids_match(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    desk.act(Builtin::MoveTabLater);
    let old = hold_reply(&mut desk);
    desk.act(Builtin::MoveTabLater);
    desk.catalog(|_, next| next.catalog.version.epoch = NEXT_BOOT);
    assert_eq!(orders(&mut desk).0, "ABCD");
    desk.act(Builtin::MoveTabLater);
    reply(&mut desk, &old, Err(refused("denied")));
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "BACD");
}

#[gpui::test]
fn restoring_a_closed_destination_does_not_restore_an_old_move(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let host = snapshot(&mut desk);
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::MoveTabLater);
    desk.catalog(|_, next| {
        next.windows.remove(2);
    });
    assert_eq!(orders(&mut desk).0, "BAD");
    desk.catalog(|_, next| next.windows = host.windows);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk), ("BACD".into(), "BACD".into()));
    desk.act(Builtin::MoveTabEarlier);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "ABCD");
}

#[gpui::test]
fn a_conflicting_host_order_ends_the_preview_and_keeps_the_next_move_live(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let first = desk.state().tab;
    desk.act(Builtin::MoveTabLater);
    desk.act(Builtin::MoveTabLater);
    desk.catalog(|_, next| next.windows.rotate_left(1));
    assert_eq!(orders(&mut desk).0, "BCDA");
    assert_eq!(desk.state().tab, first);
    desk.act(Builtin::MoveTabEarlier);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "BCAD");
}

#[gpui::test]
fn moving_marked_tabs_twice_preserves_the_selection_and_its_order(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let first = desk.state().tab;
    let second = snapshot(&mut desk).windows[1].id;
    desk.act(Builtin::TabOverview);
    desk.cx.simulate_keystrokes("space right space alt-right");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk).0, "CABD");
    desk.cx.simulate_keystrokes("alt-right");
    desk.refresh(REFRESH);
    assert_eq!(orders(&mut desk).0, "CDAB");
    assert_eq!(desk.state().tab, first);
    confirm_move(&mut desk);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "CDAB");
    desk.cx.simulate_keystrokes("enter");
    assert_eq!(desk.state().tab, second);
}

#[gpui::test]
fn dropping_a_tab_moves_its_row_before_the_catalog(cx: &mut TestAppContext) {
    let mut desk = four_tabs(cx);
    let current = desk.bounds("tab-options").center();
    let (start, end) = desk.cx.update(|_, cx| {
        let mut rows = (0..).map_while(|index| desk.driver.sidebar_row(index, cx));
        let selected = rows.find(|bounds| bounds.contains(&current)).unwrap();
        (selected.center(), rows.next().unwrap().center())
    });
    desk.grab(start);
    desk.drag_to(start + point(px(18.), px(0.)), Modifiers::none());
    desk.drag_to(end, Modifiers::none());
    desk.release(end, Modifiers::none());
    assert_eq!(orders(&mut desk), ("BACD".into(), "ABCD".into()));
    assert!(desk.bounds("tab-options").center().y > current.y);
    confirm_move(&mut desk);
    assert_eq!(orders(&mut desk).1, "BACD");
}
