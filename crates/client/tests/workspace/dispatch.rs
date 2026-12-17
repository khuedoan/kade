use super::{OTHER, Submission, TAB, Workspace, revision};
use kade_client::host::{Host, PendingLaunch};
use kade_client::session::structure::{LaunchDirectory, LaunchTarget, ReadyEdit, Rejection, Reply};
use kade_client::workspace::work::{Dispatch, Finished};
use kade_client::{Error, PaneBinding};
use kade_protocol::ProcessRef;
use kade_protocol::api::session::SessionScope;
use kade_protocol::api::window::TiledLayout;
use kade_protocol::terminal::Geometry;
use std::cell::Cell;
use std::time::Instant;

fn open(view: &mut Workspace) -> (PendingLaunch, ReadyEdit) {
    let target = LaunchTarget::Window {
        session: SessionScope::Ungrouped,
        directory: LaunchDirectory::Default,
    };
    let launch = view
        .launch_pane(OTHER, crate::test_pane(1), target)
        .expect("new window admitted");
    let Submission::Send(ready) = launch.submission else {
        panic!("expected immediate admission");
    };
    (launch.worker, ready)
}

#[test]
fn a_canceled_launch_releases_the_turn_without_opening_a_shell() {
    for viewer_lost in [false, true] {
        let mut engine = Workspace::default();
        engine.update(&revision("1", 1, 50)).unwrap();
        let (worker, ready) = open(&mut engine);
        let host = Host::local("test".into(), || unreachable!());
        let dispatch =
            || engine.dispatch_structure(&host, ready, |_| Geometry::INITIAL, |_| unreachable!());
        let change = if viewer_lost {
            drop(worker);
            let Dispatch::Worker(work) = dispatch() else {
                panic!("expected cancellation")
            };
            let reply = work.run();
            let Some(Finished::Structure(change)) = engine.finish(reply, Instant::now()) else {
                panic!("lost cancellation")
            };
            change
        } else {
            assert!(matches!(dispatch(), Dispatch::Viewer));
            let received = Cell::new(None);
            let stream = worker.register(
                "shell",
                || false,
                |reply| {
                    received.set(Some(reply));
                    true
                },
            );
            assert!(stream.is_none());
            engine.complete(received.take().unwrap()).unwrap()
        };
        assert!(matches!(change.result, Err(Error::Canceled(_))));
        assert!(change.next.is_none());
        assert!(change.reconcile);
        assert!(!engine.opening(OTHER));
        assert!(!engine.pending_write(OTHER));
    }
}

#[test]
fn a_placement_reply_cannot_assign_a_different_window() {
    let mut engine = Workspace::default();
    let snapshot = revision("1", 1, 50);
    engine.update(&snapshot).unwrap();
    let (_worker, ready) = open(&mut engine);
    let target = engine.tab(TAB).unwrap().clone();
    let receipt = Reply::Registered {
        request: ready.request().clone(),
        entry: target,
        terminal: PaneBinding {
            pane: crate::test_pane(1),
            process: engine.process("shell").unwrap(),
        },
        version: snapshot.catalog.version,
    };

    let change = engine.complete(receipt).unwrap();
    assert!(matches!(change.result, Err(Error::ReceiptTarget(_))));
    assert!(!engine.opening(OTHER));
    assert!(!engine.pending_write(OTHER));
}

#[test]
fn a_placement_reply_must_put_the_registered_process_in_the_destination() {
    let mut engine = Workspace::default();
    let snapshot = revision("1", 1, 50);
    engine.update(&snapshot).unwrap();
    let (_worker, ready) = open(&mut engine);
    let mut entry = engine.tab(TAB).unwrap().clone();
    entry.id = OTHER;
    let mut process = engine.process("shell").unwrap();
    process.block = "4".repeat(32).parse().unwrap();
    let mut version = snapshot.catalog.version;
    version.revision += 1;

    let receipt = Reply::Registered {
        request: ready.request().clone(),
        entry,
        terminal: PaneBinding {
            pane: crate::test_pane(1),
            process,
        },
        version,
    };
    let change = engine.complete(receipt).unwrap();
    assert!(matches!(change.result, Err(Error::ReceiptTarget(_))));
    assert!(change.reconcile);
    assert!(!engine.opening(OTHER));
    assert!(!engine.pending_write(OTHER));
}

#[test]
fn a_window_that_closes_before_its_first_catalog_is_no_longer_opening() {
    for reply_first in [false, true] {
        let mut engine = Workspace::default();
        engine.update(&revision("1", 1, 50)).unwrap();
        let (_worker, ready) = open(&mut engine);
        let mut entry = engine.tab(TAB).unwrap().clone();
        entry.id = OTHER;
        // The host publishes only its latest state. This revision already closed the window.
        let closed = revision("1", 3, 50);
        let mut version = closed.catalog.version;
        version.revision = 2;
        let reply = Reply::Registered {
            request: ready.request().clone(),
            entry,
            terminal: PaneBinding {
                pane: crate::test_pane(1),
                process: engine.process("shell").unwrap(),
            },
            version,
        };
        if reply_first {
            engine.complete(reply).unwrap().result.unwrap();
            assert!(engine.opening(OTHER));
            engine.update(&closed).unwrap();
        } else {
            engine.update(&closed).unwrap();
            assert!(engine.opening(OTHER));
            engine.complete(reply).unwrap().result.unwrap();
        }
        assert!(!engine.opening(OTHER), "reply first: {reply_first}");
    }
}

#[test]
fn a_surviving_viewer_fences_input_after_the_catalog_reconnects() {
    use super::step;
    use kade_client::terminal::InputError;
    use std::sync::Arc;

    let mut engine = Workspace::default();
    let initial = revision("1", 1, 50);
    engine.update(&initial).unwrap();
    let viewer_order = Arc::clone(engine.input_order().unwrap());
    engine.disconnect();
    let _input = viewer_order
        .input(&Arc::new(()), |_| Err(InputError::Full))
        .unwrap();

    engine.update(&initial).unwrap();
    assert!(matches!(
        engine.edit_layout(TAB, step(&engine, 7)),
        Err(Rejection::Full)
    ));
    assert!(!engine.pending_write(TAB));
    engine.update(&revision("2", 1, 50)).unwrap();
    let _accepted = engine.edit_layout(TAB, step(&engine, 7)).unwrap();
}
