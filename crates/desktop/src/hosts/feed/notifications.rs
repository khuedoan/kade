use super::Desktop;
use crate::scene;
use crate::session::{MAIN_WINDOW, scene_process};
use crate::window::APP_ID;
use gpui::{Entity, SystemNotification, TestAppContext, VisualTestContext, px, size};
use kade_protocol::api::activity::{HostNotice, PaneActivity};
use kade_protocol::api::block::TerminalResource;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::terminal::Activity::{self, Blocked, Done, Error, Working};
use kade_protocol::terminal::TerminalNotice;
use std::sync::Arc;
use std::time::Duration;

pub(super) fn background_host(cx: &mut TestAppContext) -> Entity<Desktop> {
    cx.update(|cx| {
        scene::prepare(cx);
        scene::configure(
            "return { workspace = { program_notifications = true } }",
            cx,
        )
        .expect("enable program notifications");
        cx.set_app_identity(APP_ID, "Kade");
    });
    let window = cx.open_window(size(px(1000.), px(720.)), scene::new);
    let desktop = cx.update(|cx| window.read(cx).expect("host window").active(cx));
    VisualTestContext::from_window(window.into(), cx).deactivate_window();
    desktop.update(cx, |app, _| {
        app.client_control.follow_scene_host_events(&app.workspace);
    });
    change_terminals(cx, &desktop, |terminals| {
        let job = scene_process("job");
        terminals.push(TerminalResource {
            name: "job".into(),
            block_id: job.block,
            process_id: job.process,
            label: None,
            session: None,
        });
    });
    desktop
}

pub(super) fn change_terminals(
    cx: &mut TestAppContext,
    desktop: &Entity<Desktop>,
    change: impl FnOnce(&mut Vec<TerminalResource>),
) {
    desktop.update(cx, |app, cx| {
        let mut snapshot =
            WorkspaceSnapshot::clone(app.workspace.catalog().workspace().expect("host snapshot"));
        snapshot.catalog.version.revision += 1;
        change(&mut snapshot.catalog.terminals);
        app.receive_workspace(&Arc::new(snapshot.into()), cx);
    });
}

pub(super) fn row(pane: &str, activity: Activity) -> PaneActivity {
    PaneActivity {
        pane: pane.into(),
        address: scene_process(pane),
        title: pane.into(),
        activity,
        summary: String::new(),
        session_id: None,
        session: None,
        tab: None,
        program: None,
        program_name: None,
    }
}

pub(super) fn report(cx: &mut TestAppContext, desktop: &Entity<Desktop>, rows: Vec<PaneActivity>) {
    desktop.update(cx, |app, cx| {
        let catalog = app.workspace.catalog().live().expect("live host");
        let activity =
            app.workspace
                .host_activity()
                .report(catalog, rows, cx.background_executor().now());
        app.receive_activity(activity, cx);
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn dock_counts_current_programs_once_across_windows(cx: &mut TestAppContext) {
    use crate::platform::macos::badge;

    let host = background_host(cx);
    let duplicate = cx.open_window(size(px(1000.), px(720.)), scene::new);
    let other = cx.update(|cx| duplicate.read(cx).unwrap().active(cx));
    report(cx, &host, vec![row("main", Blocked), row("job", Error)]);
    report(cx, &other, vec![row("main", Blocked)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 0);

    host.update(cx, |app, cx| {
        let settings = &mut app.settings.config.workspace;
        settings.program_notifications = Some(false);
        settings.macos_activity_badge = true;
        badge::configure(cx, settings);
    });
    assert_eq!(cx.update(|cx| badge::shown(cx)), 2);
    host.update(cx, |app, _| app.workspace.toggle_tabs_mute(&[MAIN_WINDOW]));
    report(cx, &host, vec![row("main", Error), row("job", Error)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 1);
    report(cx, &host, vec![row("main", Error), row("job", Done)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 0);
    host.update(cx, |app, _| app.workspace.toggle_tabs_mute(&[MAIN_WINDOW]));
    report(cx, &host, vec![row("main", Blocked), row("job", Working)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 1);
    host.update(cx, |app, cx| {
        let settings = &mut app.settings.config.workspace;
        settings.macos_activity_badge = false;
        badge::configure(cx, settings);
    });
    assert_eq!(cx.update(|cx| badge::shown(cx)), 0);
    assert_eq!(
        cx.shown_system_notifications(),
        [] as [SystemNotification; 0]
    );
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_replaced_process_and_a_lost_host_clear_the_dock_count(cx: &mut TestAppContext) {
    use crate::platform::macos::badge;

    let host = background_host(cx);
    host.update(cx, |app, cx| {
        let settings = &mut app.settings.config.workspace;
        settings.macos_activity_badge = true;
        badge::configure(cx, settings);
    });
    report(cx, &host, vec![row("job", Blocked)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 1);
    change_terminals(cx, &host, |terminals| {
        let job = terminals
            .iter_mut()
            .find(|pane| pane.name == "job")
            .unwrap();
        job.process_id = scene_process("new").process;
    });
    report(cx, &host, vec![row("job", Blocked)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 0);
    report(cx, &host, vec![row("main", Error)]);
    assert_eq!(cx.update(|cx| badge::shown(cx)), 1);
    host.update(cx, |app, cx| {
        app.disconnect_catalog();
        badge::refresh(cx);
    });
    assert_eq!(cx.update(|cx| badge::shown(cx)), 0);
}

#[gpui::test]
fn a_question_and_an_error_arrive_just_after_another_program_finishes(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![row("main", Working), row("job", Working)]);
    report(cx, &host, vec![row("main", Done), row("job", Working)]);
    assert_eq!(cx.shown_system_notifications().len(), 1);

    cx.executor().advance_clock(Duration::from_secs(5));
    report(cx, &host, vec![row("main", Done), row("job", Blocked)]);
    report(cx, &host, vec![row("main", Done), row("job", Error)]);

    let shown = cx.shown_system_notifications();
    let bodies: Vec<_> = shown.iter().map(|notice| notice.body.as_str()).collect();
    assert_eq!(
        bodies,
        [
            "Program finished",
            "Program needs attention",
            "Program reported an error"
        ]
    );
    assert_ne!(shown[0].tag, shown[1].tag);
    assert_eq!(shown[1].tag, shown[2].tag);
}

#[gpui::test]
fn a_single_report_delivers_both_urgent_changes_and_limits_each_repeat(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![]);
    report(cx, &host, vec![row("main", Blocked), row("job", Error)]);
    assert_eq!(cx.shown_system_notifications().len(), 2);
    report(cx, &host, vec![row("main", Blocked), row("job", Blocked)]);
    report(cx, &host, vec![row("main", Working), row("job", Working)]);
    report(cx, &host, vec![row("main", Blocked), row("job", Error)]);

    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0].body, "Program needs attention");
    assert_eq!(shown[1].body, "Program reported an error");
    assert_ne!(shown[0].tag, shown[1].tag);
    assert_eq!(shown[2].body, "Program needs attention");
    assert_eq!(shown[1].tag, shown[2].tag);
}

#[gpui::test]
fn ordinary_changes_in_a_single_report_share_the_host_limit(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![row("main", Working), row("job", Working)]);
    report(cx, &host, vec![row("main", Done), row("job", Done)]);
    assert_eq!(cx.shown_system_notifications().len(), 1);
    cx.executor().advance_clock(Duration::from_secs(11));
    report(cx, &host, vec![row("main", Working), row("job", Working)]);
    report(cx, &host, vec![row("main", Done), row("job", Blocked)]);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[1].body, "Program needs attention");
}

#[gpui::test]
fn a_terminal_notice_and_an_error_limit_ordinary_alerts_on_the_host(cx: &mut TestAppContext) {
    let host = background_host(cx);
    let event = HostNotice {
        pane: "main".into(),
        address: scene_process("main"),
        notice: TerminalNotice::from_text("", "Hello").unwrap(),
    };
    let terminal = |cx: &mut TestAppContext| {
        host.update(cx, |app, cx| app.show_host_terminal_notice(&event, cx));
    };
    report(cx, &host, vec![]);
    terminal(cx);
    report(cx, &host, vec![row("job", Done)]);
    cx.executor().advance_clock(Duration::from_secs(5));
    report(cx, &host, vec![row("job", Error)]);
    cx.executor().advance_clock(Duration::from_millis(9_999));
    terminal(cx);
    report(cx, &host, vec![row("job", Done)]);
    report(cx, &host, vec![row("job", Error)]);
    assert_eq!(cx.shown_system_notifications().len(), 2);
    cx.executor().advance_clock(Duration::from_millis(1));
    terminal(cx);

    let shown = cx.shown_system_notifications();
    let bodies: Vec<_> = shown.iter().map(|notice| notice.body.as_str()).collect();
    assert_eq!(bodies, ["Hello", "Program reported an error", "Hello"]);

    report(cx, &host, vec![row("job", Working)]);
    report(cx, &host, vec![row("job", Error)]);
    assert_eq!(cx.shown_system_notifications().len(), 4);
}

#[gpui::test]
fn quiet_changes_stay_quiet_when_notifications_resume(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![row("main", Blocked)]);
    host.update(cx, |app, _| {
        app.settings.config.workspace.program_notifications = Some(false);
    });
    report(cx, &host, vec![row("main", Error)]);
    host.update(cx, |app, _| {
        let settings = &mut app.settings.config.workspace;
        settings.program_notifications = Some(true);
        settings.notification_states.insert("blocked".into(), false);
    });
    report(cx, &host, vec![row("main", Blocked)]);
    host.update(cx, |app, _| {
        app.settings.config.workspace.notification_states.clear();
        app.workspace.toggle_tabs_mute(&[MAIN_WINDOW]);
    });
    report(cx, &host, vec![row("main", Error)]);
    host.update(cx, |app, _| app.workspace.toggle_tabs_mute(&[MAIN_WINDOW]));
    report(cx, &host, vec![row("main", Error)]);
    assert_eq!(
        cx.shown_system_notifications(),
        [] as [SystemNotification; 0]
    );

    report(cx, &host, vec![row("main", Blocked)]);
    assert_eq!(cx.shown_system_notifications().len(), 1);
}

#[gpui::test]
fn dismissal_and_reconnect_do_not_replay_old_alerts(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![]);
    report(cx, &host, vec![row("job", Blocked)]);
    let tag = cx.shown_system_notifications()[0].tag.clone();
    cx.update(|cx| cx.dismiss_system_notification(&tag).detach());
    cx.executor().advance_clock(Duration::from_secs(10));
    let mut question = row("job", Blocked);
    question.summary = "A new detail".into();
    report(cx, &host, vec![question]);

    host.update(cx, |app, _| app.disconnect_catalog());
    change_terminals(cx, &host, |terminals| {
        terminals.retain(|pane| pane.name != "job");
    });
    report(cx, &host, vec![row("main", Error)]);
    report(cx, &host, vec![row("main", Error), row("job", Blocked)]);
    cx.executor().advance_clock(Duration::from_secs(10));
    assert_eq!(
        cx.delivered_system_notifications(),
        [] as [SystemNotification; 0]
    );
    assert_eq!(cx.shown_system_notifications().len(), 1);

    report(cx, &host, vec![row("main", Blocked)]);
    assert_eq!(cx.shown_system_notifications().len(), 2);
}

#[gpui::test]
fn an_exited_pane_cannot_hide_a_live_error_before_the_catalog_catches_up(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![]);
    host.update(cx, |app, cx| {
        app.remove_exited_pane(app.workspace.focused_pane().unwrap(), cx);
    });
    report(cx, &host, vec![row("main", Blocked), row("job", Error)]);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].body, "Program reported an error");
}

#[gpui::test]
fn a_new_process_in_the_same_pane_has_its_own_limit(cx: &mut TestAppContext) {
    let host = background_host(cx);
    report(cx, &host, vec![]);
    report(cx, &host, vec![row("job", Blocked)]);

    let mut replacement = row("job", Blocked);
    replacement.address.process = scene_process("new").process;
    change_terminals(cx, &host, |terminals| {
        let job = terminals
            .iter_mut()
            .find(|pane| pane.name == "job")
            .unwrap();
        job.process_id = replacement.address.process;
    });
    report(cx, &host, vec![row("job", Error)]);
    report(cx, &host, vec![replacement]);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 2);
    assert_ne!(shown[0].tag, shown[1].tag);
    assert_eq!(shown[1].body, "Program needs attention");
}

#[gpui::test]
fn the_next_host_owner_keeps_the_tag_and_repeat_limits(cx: &mut TestAppContext) {
    let owner = background_host(cx);
    let root = cx.open_window(size(px(1000.), px(720.)), scene::new);
    let next = cx.update(|cx| root.read(cx).unwrap().active(cx));
    let mut window = VisualTestContext::from_window(root.into(), cx);
    window.deactivate_window();
    for host in [&owner, &next] {
        report(cx, host, vec![]);
        report(cx, host, vec![row("main", Blocked)]);
    }
    assert_eq!(cx.shown_system_notifications().len(), 1);

    owner.update(cx, |app, cx| app.transfer_host_events(next.clone(), cx));
    cx.run_until_parked();
    report(cx, &next, vec![row("main", Working)]);
    report(cx, &next, vec![row("main", Blocked)]);
    report(cx, &next, vec![row("main", Error)]);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].tag, shown[1].tag);
    assert_eq!(shown[1].body, "Program reported an error");

    window.update(|w, _| w.activate_window());
    cx.executor().advance_clock(Duration::from_secs(10));
    report(cx, &next, vec![row("main", Blocked)]);
    window.deactivate_window();
    report(cx, &next, vec![row("main", Blocked)]);
    assert_eq!(cx.shown_system_notifications().len(), 2);
}
