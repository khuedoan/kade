use super::{Builtin, Workspace, accessible_labels};
use crate::actions::Command;
use crate::session::scene_process;
use gpui::TestAppContext;
use kade_client::host::{Event as HostEvent, ServerEngine};
use kade_protocol::api::activity::{ActivityUpdate, MetadataSnapshot, MetadataVersion};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn foreground(desk: &mut Workspace, executable: &str) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let catalog = app.workspace.catalog();
            let snapshot = catalog.workspace().expect("scene catalog");
            let epoch = catalog.live_epoch().expect("live scene");
            let process = app.workspace.panes()
                [&app.workspace.layout().focused().expect("focused pane")]
                .process
                .expect("connected process");
            let mut host = ServerEngine::default();
            let lease = host.endpoint().connect();
            let connection = lease.connection();
            let now = Instant::now();
            assert!(
                host.receive(HostEvent::Opening(lease), now).is_none(),
                "the first opening has no old catalog"
            );
            host.receive(
                HostEvent::Bootstrap(connection.clone(), (*snapshot).clone()),
                now,
            )
            .expect("host accepts bootstrap");
            let metadata = MetadataSnapshot {
                version: MetadataVersion { epoch, revision: 1 },
                terminals: serde_json::from_value(serde_json::json!([
                    {
                        "address": process,
                        "ports": [],
                        "foreground": {"pid": 42, "start": 1, "name": executable}
                    }
                ]))
                .expect("valid terminal metadata"),
            };
            host.receive(
                HostEvent::Activity(connection, Ok(ActivityUpdate::Metadata(metadata))),
                now,
            )
            .expect("host applies metadata");
            let host = host.current().expect("connected host");
            app.workspace
                .record_host_activity(Arc::clone(&host.activity));
            cx.notify();
        });
    });
    desk.refresh(Duration::ZERO);
}

#[gpui::test]
fn close_confirmation_uses_the_foreground_executable(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    foreground(&mut desk, "nvim");
    desk.act(Builtin::ClosePane);
    desk.bounds("close-review");
    desk.cx.simulate_accessibility_activation();
    let labels = accessible_labels(&mut desk, true);
    for label in ["Close pane?", "Cancel", "Confirm", "Go to nvim pane"] {
        assert!(labels.iter().any(|name| name == label), "missing {label}");
    }
}

#[gpui::test]
fn close_confirmation_keeps_marked_tabs_on_cancel(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(cx, "return {workspace={close_confirmation='always'}}");
    desk.act(Builtin::NewTab);
    let next = desk.state().focus.unwrap();
    desk.reply(next, super::HostEvent::Ready);
    desk.act(Builtin::TabOverview);

    let first = desk.bounds("overview-tab-0");
    assert!(desk.cx.debug_bounds("overview-mark-0").is_none());
    desk.cx.simulate_event(gpui::LongPressEvent {
        position: first.center(),
        start_position: first.center(),
        phase: gpui::TouchPhase::Started,
    });
    desk.refresh(Duration::ZERO);
    desk.cx
        .debug_bounds("overview-remove")
        .expect("long press marked the first tab");
    desk.bounds("overview-mark-1");
    desk.cx.simulate_keystrokes("end space");
    desk.refresh(Duration::ZERO);
    desk.cx.simulate_keystrokes("delete");
    desk.refresh(Duration::ZERO);
    desk.cx
        .debug_bounds("close-review")
        .expect("Delete opened the review");

    desk.cx.simulate_keystrokes("escape");
    desk.refresh(Duration::ZERO);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    let close = desk.bounds("overview-remove");
    desk.cx
        .simulate_click(close.center(), gpui::Modifiers::none());
    desk.refresh(Duration::ZERO);

    let cancel = desk
        .cx
        .debug_bounds("close-review-cancel")
        .expect("the toolbar reopened the review");
    desk.cx
        .simulate_click(cancel.center(), gpui::Modifiers::none());
    desk.refresh(Duration::ZERO);
    desk.bounds("overview-remove");
    desk.cx.simulate_keystrokes("delete");
    desk.refresh(Duration::ZERO);

    desk.cx.simulate_keystrokes("tab");
    desk.refresh(Duration::ZERO);
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(Duration::ZERO);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(
            app.feedback.current_message().is_none(),
            "{:?}",
            app.feedback.current_message()
        );
    });
    assert!(desk.cx.debug_bounds("close-review").is_none());
    assert!(desk.cx.debug_bounds("overview-remove").is_none());
}

#[gpui::test]
fn close_confirmation_refuses_a_changed_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(cx, "return {workspace={close_confirmation='always'}}");
    desk.act(Builtin::ClosePane);
    desk.bounds("close-review");

    desk.catalog(|_, snapshot| {
        snapshot.catalog.terminals[0].process_id = scene_process("replacement").process;
    });

    let confirm = desk.bounds("close-review-confirm");
    desk.cx
        .simulate_click(confirm.center(), gpui::Modifiers::none());
    desk.refresh(Duration::ZERO);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(
            app.feedback
                .current_message()
                .is_some_and(|message| message.contains("selection changed"))
        );
        assert!(
            app.workspace
                .catalog()
                .write_in_flight(app.workspace.tabs().current().id)
                .is_none()
        );
    });
}

#[gpui::test]
fn close_confirmation_can_go_to_an_affected_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let editor = desk.state().focus.unwrap();
    foreground(&mut desk, "nvim");
    desk.act(Builtin::NewTab);
    let other = desk.state().focus.unwrap();
    desk.reply(other, super::HostEvent::Ready);
    assert_ne!(other, editor);

    desk.act(Builtin::CloseOtherTabs);
    let go_to = desk.bounds("close-review-pane-0");
    desk.cx
        .simulate_click(go_to.center(), gpui::Modifiers::none());
    desk.refresh(Duration::ZERO);
    assert!(desk.cx.debug_bounds("close-review").is_none());
    assert_eq!(desk.state().focus, Some(editor));
}

#[gpui::test]
fn close_confirmation_skips_an_idle_shell_and_honors_never(cx: &mut TestAppContext) {
    let mut idle = Workspace::open(cx);
    foreground(&mut idle, "bash");
    idle.act(Builtin::ClosePane);
    assert!(idle.cx.debug_bounds("close-review").is_none());
    idle.cx.update(|_, cx| {
        let app = idle.driver.desktop.read(cx);
        assert!(
            app.workspace
                .catalog()
                .write_in_flight(app.workspace.tabs().current().id)
                .is_some()
        );
    });

    let mut never = Workspace::with_settings(cx, "return {workspace={close_confirmation='never'}}");
    foreground(&mut never, "nvim");
    never.act(Builtin::ClosePane);
    assert!(never.cx.debug_bounds("close-review").is_none());
}

#[gpui::test]
fn close_confirmation_never_retargets_after_focus_moves(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(cx, "return {workspace={close_confirmation='always'}}");
    let survivor = desk.state().tab;
    desk.act(Builtin::NewTab);
    let closing = desk.state();
    desk.reply(closing.focus.unwrap(), super::HostEvent::Ready);
    desk.act(Builtin::CloseTab);
    desk.bounds("close-review");

    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.run(&Command::OpenTab(survivor), w, cx);
        });
    });
    desk.refresh(Duration::ZERO);
    assert_eq!(desk.state().tab, survivor);
    desk.bounds("close-review");

    desk.catalog(|_, snapshot| snapshot.windows.retain(|tab| tab.id != closing.tab));
    let confirm = desk.bounds("close-review-confirm");
    desk.cx
        .simulate_click(confirm.center(), gpui::Modifiers::none());
    desk.refresh(Duration::ZERO);
    assert_eq!(desk.state().tab, survivor);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(
            app.feedback
                .current_message()
                .is_some_and(|message| message.contains("selection changed"))
        );
    });
}
