//! Deliver replies through the desktop event handler with no live host.

use super::PendingUndo;
use crate::scene;
use crate::session::{self, Event, NEXT_BOOT, refused};
use crate::window::Desktop;
use crate::window::input::{PendingEvent, PendingInput};
use kade_client::api::close_id;
use kade_client::workspace::close::{CloseEvent, UndoRequest, UndoTarget};
use kade_protocol::BootId;

use gpui::{Context, TestAppContext, px, size};
use kade_protocol::api::catalog::{CatalogVersion, RestoreReceipt, WorkspaceSnapshot};
use kade_protocol::api::window::{SplitAxis, SplitRatio, TiledLayout, WindowView};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn desktop(cx: &mut TestAppContext, test: impl FnOnce(&mut Desktop, &mut Context<Desktop>)) {
    cx.update(scene::prepare);
    let root = cx.open_window(size(px(1100.), px(720.)), scene::new);
    cx.update(|cx| {
        let app = root.read(cx).expect("test window").active(cx);
        app.update(cx, test);
    });
}

fn publish(
    app: &mut Desktop,
    cx: &mut Context<Desktop>,
    epoch: BootId,
    revision: u64,
    tabs: Vec<WindowView>,
    names: &[String],
) {
    let panes: Vec<_> = names.iter().map(|name| json!({"name":name})).collect();
    let catalog = session::catalog(epoch, revision, &json!(panes));
    let snapshot = WorkspaceSnapshot {
        catalog: serde_json::from_value(catalog).expect("valid catalog"),
        windows: tabs,
    };
    app.update_event(Event::Catalog(snapshot), cx);
}

fn closed(version: CatalogVersion) -> Event {
    let target = UndoTarget::Tabs {
        close: close_id(),
        focus: vec![(
            "a".repeat(32).parse().unwrap(),
            session::scene_process("removed").block,
        )],
    };
    Event::Close(
        version.epoch,
        Ok(CloseEvent {
            target,
            name: "Tasks".into(),
            version,
            expires: Some(Instant::now() + Duration::from_secs(60)),
        }),
    )
}

#[gpui::test]
fn a_rejected_close_keeps_keyboard_focus_on_the_terminal(cx: &mut TestAppContext) {
    desktop(cx, |app, cx| {
        let run = app.workspace.catalog.live().unwrap().version.epoch;
        let focused = app.workspace.layout().focused().unwrap();
        app.update_event(Event::Close(run, Err(refused("Selection changed"))), cx);
        assert!(app.overlay.palette.is_none());
        #[cfg(all(feature = "visual-tests", debug_assertions))]
        assert_eq!(
            app.feedback.current_message(),
            Some("Cannot close selection. Selection changed")
        );
        assert_eq!(app.workspace.layout().focused(), Some(focused));
    });
}

#[gpui::test]
fn a_close_survives_tab_removal_but_not_a_host_restart(cx: &mut TestAppContext) {
    desktop(cx, |app, cx| {
        let old = app.workspace.catalog.live().expect("old catalog").version;
        let mut tab = app.workspace.shared_layout(0);
        tab.name = "Stale".into();
        let names = tab.blocks.clone();
        let entry = session::scene_window("b".repeat(32).parse().unwrap(), tab);
        publish(app, cx, NEXT_BOOT, 1, vec![], &[]);
        app.update_event(Event::Close(old.epoch, Err(refused("Old failure"))), cx);
        app.update_event(closed(old), cx);
        assert!(
            app.overlay.palette.is_none(),
            "a stale refusal opened a picker"
        );
        assert_ne!(app.workspace.tabs[0].name, "Stale");
        assert!(
            app.workspace.undo_offer().is_none(),
            "the previous host supplied an Undo item"
        );

        let mut newer = entry;
        newer.layout.name = "New name".into();
        publish(app, cx, NEXT_BOOT, 2, vec![newer.clone()], &names);
        let current = app
            .workspace
            .catalog
            .live()
            .expect("current catalog")
            .version;
        assert_eq!(app.workspace.tabs[0].name, "New name");

        app.update_event(Event::CatalogUnavailable, cx);
        app.update_event(closed(current), cx);
        assert!(app.workspace.undo_offer().is_none());
        publish(app, cx, NEXT_BOOT, 3, vec![newer], &names);
        assert_eq!(
            app.workspace
                .undo_offer()
                .map(|offer| offer.name)
                .as_deref(),
            Some("Tasks")
        );
    });
}

#[gpui::test]
fn a_close_received_after_the_undo_period_cannot_reopen_a_tab(cx: &mut TestAppContext) {
    desktop(cx, |app, cx| {
        let version = app.workspace.catalog.live().unwrap().version;
        let mut reply = closed(version);
        let Event::Close(_, Ok(CloseEvent { expires, .. })) = &mut reply else {
            unreachable!()
        };
        *expires = Some(Instant::now());
        app.update_event(reply, cx);
        assert!(app.undo_notice(cx).is_none());
        assert!(app.workspace.undo_offer().is_none());
    });
}

#[gpui::test]
fn a_stale_undo_cannot_consume_another_close_with_the_same_name(cx: &mut TestAppContext) {
    desktop(cx, |app, cx| {
        publish(app, cx, NEXT_BOOT, 1, vec![], &[]);
        let version = app.workspace.catalog.live().unwrap().version;
        app.update_event(closed(version), cx);

        let old = app.workspace.undo_offer().expect("first close");
        publish(app, cx, NEXT_BOOT, 2, vec![], &[]);
        let current = app.workspace.catalog.live().unwrap().version;
        app.update_event(closed(current), cx);
        let latest = app.workspace.undo_offer().expect("second close");
        assert_eq!(latest.name, old.name);
        assert!(!app.workspace.undo_close(&old));
        assert!(app.workspace.undo_close(&latest));
    });
}

#[gpui::test]
fn only_the_active_undo_reply_can_finish_a_retry(cx: &mut TestAppContext) {
    desktop(cx, |app, cx| {
        let old = app.workspace.catalog.live_epoch().expect("old catalog");
        publish(app, cx, NEXT_BOOT, 1, vec![], &[]);
        let current = app
            .workspace
            .catalog
            .live()
            .expect("current catalog")
            .version;
        app.update_event(closed(current), cx);

        let run = app
            .workspace
            .catalog
            .begin_undo(Instant::now())
            .expect("closed tab");
        app.workspace.undo = Some(PendingUndo::Request {
            origin: app.workspace.layout().focused(),
            input: PendingInput::default(),
        });

        let stale = |epoch| {
            Arc::new(UndoRequest {
                epoch,
                target: run.target.clone(),
            })
        };
        app.update_event(
            Event::UndoFinished(
                stale(old),
                Ok(RestoreReceipt {
                    version: CatalogVersion {
                        epoch: old,
                        revision: 2,
                    },
                    windows: Vec::new(),
                }),
            ),
            cx,
        );
        app.update_event(
            Event::UndoFinished(stale(current.epoch), Err(refused("stale refusal"))),
            cx,
        );
        assert!(
            matches!(app.workspace.undo, Some(PendingUndo::Request { .. })),
            "lost the retry"
        );
        assert!(
            app.overlay.palette.is_none(),
            "a stale Undo opened a picker"
        );

        app.input.cancel_pending_input(&mut app.workspace);
        app.update_event(Event::UndoFinished(run, Err(refused("retry failed"))), cx);
        assert!(app.workspace.undo.is_none(), "the retry is still pending");
        assert_eq!(
            app.workspace
                .undo_offer()
                .map(|offer| offer.name)
                .as_deref(),
            Some("Tasks")
        );
        assert_eq!(
            app.overlay
                .palette
                .as_ref()
                .and_then(|p| p.notice.as_deref()),
            Some("retry failed")
        );
    });
}
