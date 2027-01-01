//! Submit names through Kade's palette. Hold the independent catalog and command replies.

use super::{Builtin, REFRESH, State, Workspace, accessible_labels};
use crate::session::{Event, TEST_BOOT, refused};
use kade_client::PaneId;
use kade_protocol::api::window::SplitDirection;

use gpui::TestAppContext;
use kade_client::block::label::Rename;
use kade_protocol::api::catalog::CatalogVersion;

fn submit(desk: &mut Workspace, keys: &str) {
    desk.act(Builtin::RenamePane);
    desk.cx.simulate_keystrokes("ctrl-a backspace");
    if !keys.is_empty() {
        desk.cx.simulate_keystrokes(keys);
    }
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(REFRESH);
}

fn check(desk: &mut Workspace, before: &State, expected: &str) {
    let state = desk.state();
    assert_eq!(state.tab, before.tab, "rename switched tabs");
    assert_eq!(state.focus, before.focus, "rename moved input focus");
    assert_eq!(
        state.panes.len(),
        before.panes.len(),
        "rename changed the pane count"
    );
    for (now, old) in state.panes.iter().zip(&before.panes) {
        assert_eq!(now.id, old.id, "rename replaced a pane");
        assert_eq!(now.tile, old.tile, "rename moved a divider");
        assert_eq!(now.grid, old.grid, "rename resized a terminal");
    }

    desk.cx.update(|_, cx| {
        let desktop = desk.driver.desktop.read(cx);
        assert!(
            desktop.overlay.palette.is_none(),
            "rename reopened the picker"
        );
        assert_eq!(
            desktop.workspace.pane_label(
                &desktop.workspace.panes()
                    [&desktop.workspace.layout().focused().expect("focused pane")]
            ),
            expected,
            "incorrect pane title"
        );
    });

    let labels = accessible_labels(desk, false);
    assert!(
        labels
            .iter()
            .any(|text| text == expected || text == &format!("Drag pane {expected}")),
        "missing {expected} on screen: {labels:?}"
    );
}

#[gpui::test(iterations = 3)]
fn local_set_repeat_and_clear_keep_the_shell_and_restore_its_title(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    desk.cx.simulate_accessibility_activation();
    let before = desk.state();

    for _ in 0..2 {
        submit(&mut desk, "r e v i e w");
        check(&mut desk, &before, "review");
    }

    submit(&mut desk, "");
    check(&mut desk, &before, "Shell 2");
}

fn event(desk: &mut Workspace, message: Event) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(message, cx);
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
}

fn publish(desk: &mut Workspace, revision: u64, label: &str) {
    desk.catalog(|app, snapshot| {
        let pane = &app.workspace.panes()[&app.workspace.layout().focused().expect("focused pane")];
        snapshot.catalog.version.revision = revision;
        snapshot
            .catalog
            .terminals
            .iter_mut()
            .find(|item| item.name == pane.resource)
            .expect("published pane")
            .label = Some(label.into());
    });
}

fn pending(desk: &mut Workspace) -> Rename {
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let pane = &app.workspace.panes()[&app.workspace.layout().focused().expect("focused pane")];
        let request = app
            .workspace
            .catalog()
            .pending_rename(pane.process.expect("live pane process"))
            .expect("pending host rename");
        assert_eq!(
            Some(request.process()),
            pane.process,
            "request targeted a different terminal"
        );
        request.clone()
    })
}

const fn accepted(id: PaneId, request: Rename, revision: u64) -> Event {
    let version = CatalogVersion {
        epoch: TEST_BOOT,
        revision,
    };
    Event::PaneRenamed(id, request, Ok(version))
}

#[gpui::test(iterations = 3)]
fn a_hosted_label_survives_late_replies_and_rolls_back_only_the_rejected_edit(
    cx: &mut TestAppContext,
) {
    use crate::connection::Host;

    let directory = tempfile::tempdir().unwrap();
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = super::host::with_hosts(cx, [remote], true);
    desk.split();
    publish(&mut desk, 2, "old");
    desk.cx.simulate_accessibility_activation();
    let before = desk.state();
    let id = before.focus.unwrap();

    submit(&mut desk, "f i r s t");
    check(&mut desk, &before, "first");
    let first = pending(&mut desk);
    assert_eq!(
        first.epoch(),
        TEST_BOOT,
        "the first rename lost the target host"
    );
    submit(&mut desk, "n e x t");
    check(&mut desk, &before, "next");
    assert!(pending(&mut desk).matches(&first));

    event(&mut desk, accepted(id, first.clone(), 4));
    check(&mut desk, &before, "next");
    let next = pending(&mut desk);
    assert_eq!(next.label(), Some("next"));
    publish(&mut desk, 3, "older");
    event(&mut desk, accepted(id, first, 4));
    check(&mut desk, &before, "next");

    event(
        &mut desk,
        Event::PaneRenamed(id, next, Err(refused("Storage full"))),
    );
    check(&mut desk, &before, "first");
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(
                app.feedback
                    .render(app.settings.ui(), 1300, None, cx)
                    .is_some()
            );
        });
    });
    publish(&mut desk, 4, "first");
    check(&mut desk, &before, "first");

    submit(&mut desk, "l a s t");
    let last = pending(&mut desk);
    publish(&mut desk, 5, "last");
    event(
        &mut desk,
        Event::PaneRenamed(id, last, Err(refused("Lost reply"))),
    );
    check(&mut desk, &before, "last");

    submit(&mut desk, "o n e");
    let one = pending(&mut desk);
    submit(&mut desk, "t w o");
    event(&mut desk, Event::CatalogUnavailable);
    event(
        &mut desk,
        Event::PaneRenamed(id, one, Err(refused("Lost reply"))),
    );
    let two = pending(&mut desk);
    assert_eq!(two.epoch(), TEST_BOOT);
    check(&mut desk, &before, "two");

    event(
        &mut desk,
        Event::PaneRenamed(id, two, Err(refused("The host restarted"))),
    );
    check(&mut desk, &before, "last");
}

#[gpui::test]
fn a_cached_catalog_cannot_start_a_remote_edit_after_disconnect(cx: &mut TestAppContext) {
    use crate::actions::Command;
    use crate::connection::Host;

    let directory = tempfile::tempdir().expect("isolated host");
    let remote = Host::directory(directory.path()).expect("workspace directory");
    let mut desk = super::host::with_hosts(cx, [remote], false);
    publish(&mut desk, 1, "first");
    let original = desk.state();
    let id = original.focus.expect("active terminal");
    event(&mut desk, Event::CatalogUnavailable);

    desk.cx.update(|window, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(
            app.workspace.catalog().version().is_some(),
            "lost cached catalog"
        );
        assert!(
            app.workspace.catalog().live_version().is_none(),
            "still online"
        );
        for command in [
            Command::Action(Builtin::NewTab),
            Command::Action(Builtin::NewTerminal),
            Command::Action(Builtin::RenamePane),
            Command::SetPaneLabel(id, Some("stale".into())),
        ] {
            assert!(
                !app.can_run(&command, window),
                "accepted a disconnected edit"
            );
        }
    });

    desk.act(Builtin::NewTab);
    desk.act(Builtin::Split(SplitDirection::Right));
    let after = desk.state();
    assert_eq!(after.tabs, original.tabs);
    assert_eq!(after.panes.len(), original.panes.len());
    assert_eq!(after.focus, original.focus);

    publish(&mut desk, 2, "current");
    submit(&mut desk, "n e w");
    assert_eq!(pending(&mut desk).epoch(), TEST_BOOT);
}
