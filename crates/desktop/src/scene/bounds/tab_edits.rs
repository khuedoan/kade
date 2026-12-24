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
