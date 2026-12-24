use super::notifications::{background_host, change_terminals, report, row};
use super::{Change, Desktop, Feed, History, HostViews, Snapshot};
use crate::actions::{Command, TabMark};
use crate::hosts::HostViewId;
use crate::notifications::open as open_alert;
use crate::scene::{self, Builtin};
use crate::session::{MAIN_WINDOW, scene_process, test_session, test_tab};
use crate::workspace::{View, WorkspaceView};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};
use kade_protocol::api::activity::HostNotice;
use kade_protocol::api::catalog::{FocusRequest, WorkspaceSnapshot};
use kade_protocol::terminal::Activity::{Blocked, Error, Working};
use kade_protocol::terminal::TerminalNotice;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

struct Windows {
    owner: Entity<Desktop>,
    second: Entity<Desktop>,
    feed: Entity<Feed>,
}

fn window(cx: &TestAppContext, desktop: &Entity<Desktop>) -> VisualTestContext {
    let handle = cx.read(|cx| {
        desktop
            .read(cx)
            .machines
            .host_window(cx)
            .expect("host window")
    });
    VisualTestContext::from_window(handle.into(), cx)
}

fn run(cx: &TestAppContext, desktop: &Entity<Desktop>, command: impl Into<Command>) -> bool {
    window(cx, desktop)
        .update(|w, cx| desktop.update(cx, |app, cx| app.try_run(&command.into(), w, cx)))
}

fn windows(cx: &mut TestAppContext) -> Windows {
    let owner = background_host(cx);
    let root = cx.open_window(size(px(1000.), px(720.)), scene::new);
    let second = cx.read(|cx| root.read(cx).expect("second window").active(cx));
    let (host, mut catalog) = cx.read(|cx| {
        let view = &owner.read(cx).workspace;
        (
            view.host().clone(),
            WorkspaceSnapshot::clone(view.catalog().workspace().expect("owner snapshot")),
        )
    });
    let mut job = catalog.windows[0].clone();
    job.id = test_tab("job");
    job.session = Some(test_session("Development"));
    job.layout.name = "Job".into();
    job.layout.automatic_name = false;
    job.focus.focused_block_id = scene_process("job").block;
    job.layout.blocks[0] = job.focus.focused_block_id;
    catalog.catalog.terminals[1].session = job.session;
    catalog.windows.push(job);
    catalog.validate().expect("valid two-tab workspace");

    let feed = cx.new(|_| Feed {
        host: host.clone(),
        views: Rc::new(HostViews::new(HostViewId::of(&owner))),
        current: Some(Snapshot {
            workspace: Arc::new(catalog.into()),
            activity: Arc::default(),
        }),
        connection: None,
        paths: None,
        network: History::default(),
        forwards: BTreeMap::new(),
    });
    for desktop in [&owner, &second] {
        desktop.update(cx, |app, cx| {
            app.workspace = WorkspaceView::new(
                (host.clone(), None),
                View::Scene(scene::Services::default()),
                Some(feed.clone()),
                cx,
                Desktop::event_sender(cx),
            );
            app.follow_host(cx);
        });
    }
    second.update(cx, |app, _| app.workspace.select_view());
    assert!(
        run(cx, &second, Command::OpenTab(test_tab("job"))),
        "open Job in the second window"
    );
    window(cx, &second).deactivate_window();
    cx.read(|cx| {
        let view = &owner.read(cx).workspace;
        assert_eq!(
            view.tabs().current().id,
            MAIN_WINDOW,
            "keep the first selection"
        );
        assert!(
            view.attached_pane("job").is_none(),
            "keep Job unopened in the first window"
        );
        assert_eq!(
            second.read(cx).workspace.tabs().current().id,
            test_tab("job"),
            "select Job in the second window"
        );
    });

    Windows {
        owner,
        second,
        feed,
    }
}

#[cfg(debug_assertions)]
fn labels(window: &mut VisualTestContext) -> BTreeMap<String, String> {
    window.update(|w, cx| {
        w.draw(cx).clear(cx);
        let json = w.debug_a11y_tree_json().expect("active accessibility tree");
        let tree: serde_json::Value = serde_json::from_str(&json).expect("accessibility tree JSON");
        tree["nodes"]
            .as_object()
            .expect("accessibility nodes")
            .values()
            .filter_map(|node| {
                let aria = &node["aria"];
                Some((
                    aria["label"].as_str()?.to_owned(),
                    aria["description"].as_str().unwrap_or_default().to_owned(),
                ))
            })
            .collect()
    })
}

#[cfg(debug_assertions)]
#[gpui::test]
fn the_sidebar_shows_marks_on_a_tab_only_the_other_window_opened(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    let mut first = window(cx, &owner);
    first.simulate_accessibility_activation();
    let mut job = row("job", Blocked);
    job.summary = "Review the build".into();
    report(cx, &owner, vec![job]);
    assert_eq!(labels(&mut first)["Job"], "Review the build");
    assert!(run(cx, &second, Builtin::MuteTab));
    assert!(run(cx, &second, Builtin::MarkTabUnread));
    assert_eq!(labels(&mut first)["● Muted · Job"], "");
    assert!(run(cx, &second, Builtin::UnmuteTab));
    assert_eq!(labels(&mut first)["● Job"], "Review the build");
    assert!(run(cx, &owner, Builtin::ToggleActivitySidebar));
    let shows_job = |window: &mut VisualTestContext| {
        labels(window)
            .values()
            .any(|text| text.ends_with(" · Review the build"))
    };
    assert!(shows_job(&mut first));
    assert!(run(cx, &second, Builtin::MuteTab));
    assert!(!shows_job(&mut first));
    assert!(run(cx, &second, Builtin::UnmuteTab));
    assert!(shows_job(&mut first));
    assert!(cx.read(|cx| owner.read(cx).workspace.attached_pane("job").is_none()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn a_collapsed_session_keeps_unread_on_a_tab_while_it_opens(cx: &mut TestAppContext) {
    let Windows { owner, .. } = windows(cx);
    let mut first = window(cx, &owner);
    first.simulate_accessibility_activation();
    let session = test_session("Development");
    assert!(run(cx, &owner, Command::NewSessionTab(session)));
    assert!(run(cx, &owner, Builtin::MarkTabUnread));
    owner.update(cx, |app, cx| {
        let view = &mut app.workspace;
        assert!(view.catalog().opening(view.tabs().current().id));
        view.toggle_sidebar_group(Some(session));
        cx.notify();
    });
    assert_eq!(labels(&mut first)["Development"], "Unread");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn a_collapsed_session_counts_unopened_unread_tabs_unless_muted(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    let mut first = window(cx, &owner);
    first.simulate_accessibility_activation();
    owner.update(cx, |app, cx| {
        app.workspace
            .toggle_sidebar_group(Some(test_session("Development")));
        cx.notify();
    });
    assert_eq!(labels(&mut first)["Development"], "");
    assert!(run(cx, &second, Builtin::MarkTabUnread));
    assert_eq!(labels(&mut first)["Development"], "Unread");
    assert!(run(cx, &second, Builtin::MuteTab));
    assert_eq!(labels(&mut first)["Development"], "");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn the_sidebar_menu_changes_a_mark_without_opening_the_tab(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};

    let Windows { owner, second, .. } = windows(cx);
    assert!(run(cx, &second, Builtin::MuteTab));
    let mut first = window(cx, &owner);
    first.update(|w, _| w.activate_window());
    first.simulate_accessibility_activation();
    let _ = labels(&mut first);
    let job = cx.read(|cx| {
        let root = owner.read(cx).machines.host_window(cx).unwrap();
        root.read(cx)
            .unwrap()
            .driver(cx)
            .sidebar_row(2, cx)
            .unwrap()
            .center()
    });
    first.simulate_mouse_down(job, MouseButton::Right, Modifiers::none());
    first.simulate_mouse_up(job, MouseButton::Right, Modifiers::none());
    let menu = labels(&mut first);
    assert!(menu.contains_key("Unmute tab"), "{menu:?}");
    for action in ["Rename tab", "Move to session…", "Close tab"] {
        assert!(
            menu.contains_key(action),
            "{action} is missing from {menu:?}"
        );
    }
    first.simulate_keystrokes("down down down enter");
    assert!(labels(&mut first).contains_key("Job"));
    cx.read(|cx| {
        let view = &owner.read(cx).workspace;
        assert_eq!(view.tabs().current().id, MAIN_WINDOW);
        assert!(view.attached_pane("job").is_none());
    });
    assert!(run(cx, &second, Builtin::MuteTab));
}

#[gpui::test]
fn the_alert_owner_honors_mute_before_it_opens_the_tab(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    let notice = HostNotice {
        pane: "job".into(),
        address: scene_process("job"),
        notice: TerminalNotice::from_text("", "Build").unwrap(),
    };
    report(cx, &owner, vec![row("job", Working)]);
    assert!(run(cx, &second, Builtin::MuteTab));
    owner.update(cx, |app, cx| app.show_host_terminal_notice(&notice, cx));
    report(cx, &owner, vec![row("job", Blocked)]);
    assert!(
        cx.shown_system_notifications().is_empty(),
        "{:?}",
        cx.shown_system_notifications()
    );

    assert!(run(cx, &second, Builtin::UnmuteTab));
    owner.update(cx, |app, cx| app.show_host_terminal_notice(&notice, cx));
    report(cx, &owner, vec![row("job", Error)]);
    let shown = cx.shown_system_notifications();
    assert_eq!(
        shown.iter().map(|n| n.body.as_str()).collect::<Vec<_>>(),
        ["Build", "Program reported an error"]
    );
}

fn job_alert(cx: &mut TestAppContext, owner: &Entity<Desktop>) -> gpui::SharedString {
    report(cx, owner, vec![row("job", Working)]);
    report(cx, owner, vec![row("job", Blocked)]);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "one alert for the blocked job");
    shown[0].tag.clone()
}

fn click_job_alert(cx: &TestAppContext, tag: &str, expected: &Entity<Desktop>) {
    cx.update(|cx| open_alert(tag, cx));
    cx.read(|cx| {
        let app = expected.read(cx);
        assert_eq!(
            cx.active_window(),
            Some(app.machines.host_window(cx).expect("live window").into()),
            "bring the window showing Job forward"
        );
        let pane = app.workspace.focused_pane().expect("focused Job pane");
        assert_eq!(
            app.workspace.panes()[&pane].process,
            Some(scene_process("job")),
            "focus the process that sent the alert"
        );
    });
}

#[gpui::test]
fn an_alert_opens_the_window_already_showing_the_reporting_pane(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    window(cx, &second).update(|w, cx| w.draw(cx).clear(cx));
    let tag = job_alert(cx, &owner);
    window(cx, &owner).update(|w, _| w.activate_window());
    cx.run_until_parked();
    click_job_alert(cx, &tag, &second);
    cx.read(|cx| {
        let first = &owner.read(cx).workspace;
        assert_eq!(first.tabs().current().id, MAIN_WINDOW);
        assert!(first.attached_pane("job").is_none());
    });
}

#[gpui::test]
fn an_alert_prefers_the_front_window_when_both_show_the_pane(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    let tag = job_alert(cx, &owner);
    assert!(run(cx, &owner, Command::OpenTab(test_tab("job"))));
    for view in [&owner, &second] {
        window(cx, view).update(|w, cx| {
            w.draw(cx).clear(cx);
            w.activate_window();
        });
        cx.run_until_parked();
    }
    window(cx, &second).deactivate_window();
    cx.run_until_parked();
    click_job_alert(cx, &tag, &second);
    window(cx, &owner).update(|w, _| w.activate_window());
    click_job_alert(cx, &tag, &owner);
}

#[gpui::test]
fn an_alert_skips_an_unrelated_host_feed_with_the_same_ids(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    let tag = job_alert(cx, &owner);
    let unrelated = windows(cx);
    window(cx, &unrelated.second).update(|w, cx| {
        w.draw(cx).clear(cx);
        w.activate_window();
    });
    click_job_alert(cx, &tag, &second);
}

#[gpui::test]
fn an_alert_uses_the_front_window_if_no_view_shows_the_pane(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    window(cx, &second).update(|w, cx| w.draw(cx).clear(cx));
    let tag = job_alert(cx, &owner);
    assert!(run(cx, &second, Command::OpenTab(MAIN_WINDOW)));
    window(cx, &second).update(|w, _| w.activate_window());
    cx.run_until_parked();
    click_job_alert(cx, &tag, &second);
    cx.read(|cx| {
        let first = &owner.read(cx).workspace;
        assert_eq!(first.tabs().current().id, MAIN_WINDOW);
        assert!(first.attached_pane("job").is_none());
    });
    assert!(run(cx, &second, Command::OpenTab(MAIN_WINDOW)));
    window(cx, &owner).update(|w, _| w.activate_window());
    cx.run_until_parked();
    click_job_alert(cx, &tag, &owner);
    cx.read(|cx| {
        let other = &second.read(cx).workspace;
        assert_eq!(other.tabs().current().id, MAIN_WINDOW);
        assert!(other.attached_pane("job").is_some());
    });
}

#[gpui::test]
fn an_alert_uses_the_owner_after_the_other_window_closes(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    let tag = job_alert(cx, &owner);
    window(cx, &second).update(|w, _| w.remove_window());
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    click_job_alert(cx, &tag, &owner);
}

#[gpui::test]
fn a_stale_alert_cannot_activate_a_window_still_showing_the_old_process(cx: &mut TestAppContext) {
    let Windows { owner, second, .. } = windows(cx);
    window(cx, &second).update(|w, cx| w.draw(cx).clear(cx));
    let tag = job_alert(cx, &owner);
    change_terminals(cx, &owner, |terminals| {
        let job = terminals
            .iter_mut()
            .find(|pane| pane.name == "job")
            .unwrap();
        job.process_id = scene_process("replacement").process;
    });
    cx.update(|cx| open_alert(&tag, cx));
    cx.read(|cx| {
        assert!(cx.active_window().is_none());
        assert!(owner.read(cx).workspace.attached_pane("job").is_none());
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_dock_follows_mute_without_another_report_or_a_local_screen(cx: &mut TestAppContext) {
    use crate::platform::macos::badge;

    let Windows { owner, second, .. } = windows(cx);
    owner.update(cx, |app, cx| {
        let settings = &mut app.settings.config.workspace;
        settings.macos_activity_badge = true;
        badge::configure(cx, settings);
    });
    report(cx, &owner, vec![row("job", Blocked), row("main", Error)]);
    assert_eq!(cx.read(badge::shown), 2);
    assert!(run(cx, &second, Builtin::MuteTab));
    assert_eq!(cx.read(badge::shown), 1);
    assert!(run(cx, &second, Builtin::UnmuteTab));
    assert_eq!(cx.read(badge::shown), 2);
}

#[gpui::test]
fn a_checkpoint_from_the_other_window_restores_both_marks_and_its_own_selection(
    cx: &mut TestAppContext,
) {
    let Windows { owner, second, .. } = windows(cx);
    let initial = cx.read(|cx| owner.read(cx).workspace.checkpoint().unwrap());
    assert_eq!(initial.tabs.len(), 1);
    assert_eq!(initial.tabs[0].id, MAIN_WINDOW);
    assert!(run(cx, &second, Builtin::MuteTab));
    assert!(run(cx, &second, Builtin::MarkTabUnread));
    let bytes = owner.update(cx, |app, _| {
        app.workspace.select_view();
        assert!(app.workspace.attached_pane("job").is_none());
        serde_json::to_vec(&app.workspace.checkpoint().unwrap()).unwrap()
    });
    let root = cx.open_window(size(px(1000.), px(720.)), scene::new);
    let restored = cx.read(|cx| root.read(cx).unwrap().active(cx));
    restored.update(cx, |app, _| {
        app.restore_view_checkpoint(serde_json::from_slice(&bytes).unwrap());
    });
    let flags = || {
        cx.read(|cx| {
            let saved = restored.read(cx).workspace.checkpoint().unwrap();
            saved
                .tabs
                .into_iter()
                .map(|tab| (tab.id, tab.muted, tab.unread))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        cx.read(|cx| restored.read(cx).workspace.tabs().current().id),
        MAIN_WINDOW
    );
    assert_eq!(
        flags(),
        [(MAIN_WINDOW, false, false), (test_tab("job"), true, true)]
    );
    assert!(run(cx, &restored, Command::OpenTab(test_tab("job"))));
    assert_eq!(
        flags(),
        [(MAIN_WINDOW, false, false), (test_tab("job"), true, false)]
    );
}

fn publish(cx: &mut TestAppContext, feed: &Entity<Feed>, snapshot: WorkspaceSnapshot) {
    feed.update(cx, |feed, cx| {
        feed.publish(
            Change::Workspace,
            Some(Snapshot {
                workspace: Arc::new(snapshot.into()),
                activity: Arc::default(),
            }),
            None,
            cx,
        );
    });
}

#[gpui::test]
fn only_the_selected_window_follows_a_focus_request(cx: &mut TestAppContext) {
    let Windows {
        owner,
        second,
        feed,
    } = windows(cx);
    let mut snapshot =
        cx.read(|cx| WorkspaceSnapshot::clone(&feed.read(cx).current.as_ref().unwrap().workspace));
    for (pane, target) in [("main", MAIN_WINDOW), ("job", test_tab("job"))] {
        snapshot.catalog.version.revision += 1;
        snapshot.catalog.focus = Some(FocusRequest {
            block_id: scene_process(pane).block,
            revision: snapshot.catalog.version.revision,
        });
        snapshot.validate().expect("host focus request");
        publish(cx, &feed, snapshot.clone());
        cx.read(|cx| {
            assert_eq!(
                second.read(cx).workspace.tabs().current().id,
                target,
                "the selected view follows the host"
            );
            assert_eq!(
                owner.read(cx).workspace.tabs().current().id,
                MAIN_WINDOW,
                "the delivery owner keeps its own selection"
            );
        });
    }
}

#[gpui::test]
fn a_closed_tab_loses_its_marks_even_if_the_host_restores_its_id(cx: &mut TestAppContext) {
    let Windows {
        owner,
        second,
        feed,
    } = windows(cx);
    assert!(run(cx, &second, Builtin::MuteTab));
    assert!(run(cx, &second, Builtin::MarkTabUnread));
    let mut original =
        cx.read(|cx| WorkspaceSnapshot::clone(&feed.read(cx).current.as_ref().unwrap().workspace));
    let mut removed = original.clone();
    removed.catalog.version.revision += 1;
    removed.windows.pop();
    removed.catalog.terminals.pop();
    original.catalog.version.revision += 2;
    publish(cx, &feed, removed);
    for mark in [
        TabMark::Mute,
        TabMark::Unmute,
        TabMark::Read,
        TabMark::Unread,
    ] {
        assert!(!run(cx, &owner, Command::MarkTab(test_tab("job"), mark)));
    }
    publish(cx, &feed, original);
    let saved = cx.read(|cx| owner.read(cx).workspace.checkpoint().unwrap());
    assert_eq!(saved.tabs.len(), 1);
    assert!(run(cx, &owner, Command::OpenTab(test_tab("job"))));
    assert!(run(cx, &owner, Builtin::MuteTab));
}
