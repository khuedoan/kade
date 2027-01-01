use super::{
    Builtin, HostEvent, KEY_EVENT_CAPACITY, TerminalEvent, Workspace, key, terminal_writes,
};
use crate::resume::ViewPreferences;
use crate::scene;
use crate::session::{self, Event, TEST_BOOT};
use crate::workspace::View;
use gpui::{TestAppContext, VisualTestContext, px, size};
use kade_client::PaneId;
use kade_client::hub::checkpoint::{Checkpoint, TabState};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::session::SessionView;
use kade_protocol::terminal::KeyAction::{Press, Release};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn opening(cx: &mut TestAppContext) -> Workspace {
    cx.update(scene::prepare);
    let root = cx.open_window(size(px(1300.), px(780.)), |window, cx| {
        let services = scene::Services::without_catalog();
        scene::Workspace::with_views(
            [(scene::local_host(), None, View::Scene(services))],
            None,
            window,
            cx,
        )
    });
    let driver = cx.update(|cx| root.read(cx).expect("open startup window").driver(cx));
    let mut desk = Workspace {
        cx: VisualTestContext::from_window(root.into(), cx),
        driver,
    };
    desk.cx.update(|window, _| window.activate_window());
    desk.refresh(Duration::ZERO);
    assert!(
        desk.state().focus.is_none(),
        "no pane before the first catalog"
    );
    desk
}

fn snapshot(empty: bool) -> WorkspaceSnapshot {
    let wire = if empty {
        session::catalog(TEST_BOOT, 1, &json!([]))
    } else {
        let mut wire = session::catalog(TEST_BOOT, 1, &json!([{"name":"existing"}]));
        let block = session::scene_process("existing").block;
        wire["windows"] = json!([{
            "id":session::MAIN_WINDOW, "is_active":true, "focused_block_id":block,
            "layout":{"name":"Existing","blocks":[block],"tree":{"k":"p","i":0}}
        }]);
        wire
    };
    serde_json::from_value(wire).expect("valid startup catalog")
}

fn bootstrap(desk: &mut Workspace, snapshot: WorkspaceSnapshot) -> PaneId {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.receive_workspace(&Arc::new(snapshot.into()), cx);
        });
    });
    desk.refresh(Duration::ZERO);
    desk.state().focus.expect("selected terminal")
}

#[gpui::test]
fn startup_delivers_the_full_command_to_the_new_first_terminal(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "e", Press);
    key(&mut desk, "e", Release);
    let pane = bootstrap(&mut desk, snapshot(true));
    desk.reply(pane, HostEvent::Terminal(TerminalEvent::Reset));
    key(&mut desk, "c", Press);
    key(&mut desk, "c", Release);
    assert!(terminal_writes(&mut desk, pane).is_empty());
    desk.reply(pane, HostEvent::Ready);
    key(&mut desk, "enter", Press);

    let sent = terminal_writes(&mut desk, pane);
    let keys: Vec<_> = sent
        .iter()
        .map(|input| {
            let key = input.key_event().unwrap();
            (key.key.as_str(), key.action)
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("e", Press),
            ("e", Release),
            ("c", Press),
            ("c", Release),
            ("enter", Press)
        ]
    );
    desk.reply(pane, HostEvent::Ready);
    assert!(terminal_writes(&mut desk, pane).is_empty());
}

#[gpui::test]
fn startup_never_sends_a_command_suffix_to_an_unverified_terminal(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "x", Press);
    let pane = bootstrap(&mut desk, snapshot(false));
    key(&mut desk, "escape", Press);
    key(&mut desk, "escape", Release);
    key(&mut desk, "z", Press);
    desk.reply(pane, HostEvent::Ready);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(
            app.feedback
                .current_message()
                .is_some_and(|text| text.contains("Startup input discarded")
                    && text.contains("retype the full command"))
        );
    });
    super::assert_input_paused(&mut desk, pane);
}

#[gpui::test]
fn startup_disconnect_discards_the_prefix_and_blocks_the_suffix(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "x", Press);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(Event::CatalogUnavailable, cx);
        });
    });
    let pane = bootstrap(&mut desk, snapshot(true));
    desk.reply(pane, HostEvent::Ready);
    super::assert_input_paused(&mut desk, pane);
}

#[gpui::test]
fn startup_replays_only_when_the_catalog_confirms_the_checkpoint_target(cx: &mut TestAppContext) {
    for regrouped in [false, true] {
        let mut desk = opening(cx);
        let mut catalog = snapshot(false);
        desk.cx.update(|_, cx| {
            desk.driver.desktop.update(cx, |app, _| {
                app.restore_view_checkpoint(Checkpoint {
                    structure: Arc::new(catalog.clone()),
                    tabs: vec![TabState {
                        id: session::MAIN_WINDOW,
                        muted: false,
                        unread: false,
                    }],
                    active: Some(session::MAIN_WINDOW),
                    preferences: ViewPreferences::default(),
                });
            });
        });
        let cached = desk.state().focus.expect("checkpoint terminal");
        desk.refresh(Duration::ZERO);
        key(&mut desk, "x", Press);
        if regrouped {
            let id = session::test_session("Release");
            catalog.catalog.sessions.push(SessionView {
                id,
                name: "Release".into(),
            });
            catalog.catalog.terminals[0].session = Some(id);
            catalog.windows[0].session = Some(id);
            catalog.catalog.version.revision += 1;
        }
        let pane = bootstrap(&mut desk, catalog);
        assert_eq!(pane, cached);
        desk.reply(pane, HostEvent::Ready);
        if regrouped {
            super::assert_input_paused(&mut desk, pane);
        } else {
            let sent = terminal_writes(&mut desk, pane);
            assert!(
                matches!(sent.as_slice(), [input] if input.key_event().is_some_and(|key| key.key == "x"))
            );
        }
    }
}

#[gpui::test]
fn startup_overflow_discards_the_whole_batch(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    for _ in 0..=KEY_EVENT_CAPACITY {
        key(&mut desk, "x", Press);
    }
    let pane = bootstrap(&mut desk, snapshot(true));
    desk.reply(pane, HostEvent::Ready);
    super::assert_input_paused(&mut desk, pane);
}

#[gpui::test]
fn startup_viewer_reconnect_cannot_replay_old_keys(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "x", Press);
    let pane = bootstrap(&mut desk, snapshot(true));
    desk.reply(pane, HostEvent::Reconnecting);
    desk.reply(pane, HostEvent::Ready);
    super::assert_input_paused(&mut desk, pane);
}

#[gpui::test]
fn startup_palette_does_not_inherit_or_release_terminal_input(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "x", Press);
    let pane = bootstrap(&mut desk, snapshot(true));
    desk.act(Builtin::OpenCommandPalette);
    key(&mut desk, "q", Press);
    key(&mut desk, "escape", Press);
    desk.reply(pane, HostEvent::Ready);
    super::assert_input_paused(&mut desk, pane);
}

#[gpui::test]
fn startup_focus_change_cannot_send_pending_input_to_either_tab(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "x", Press);
    let first = bootstrap(&mut desk, snapshot(true));
    desk.act(Builtin::NewTab);
    let next = desk.state().focus.expect("new tab");
    assert_ne!(first, next);

    desk.reply(first, HostEvent::Ready);
    desk.reply(next, HostEvent::Ready);
    assert!(terminal_writes(&mut desk, first).is_empty());
    super::assert_input_paused(&mut desk, next);
}

#[gpui::test]
fn startup_escape_discards_the_old_batch_and_accepts_new_input(cx: &mut TestAppContext) {
    let mut desk = opening(cx);
    key(&mut desk, "x", Press);
    let pane = bootstrap(&mut desk, snapshot(true));
    key(&mut desk, "escape", Press);
    key(&mut desk, "escape", Release);
    key(&mut desk, "y", Press);
    desk.reply(pane, HostEvent::Ready);

    let sent = terminal_writes(&mut desk, pane);
    assert!(
        matches!(sent.as_slice(), [input] if input.key_event().is_some_and(|key| key.key == "y"))
    );
}
