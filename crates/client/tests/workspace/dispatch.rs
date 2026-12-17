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

#[test]
fn lean_launch_recovery() {
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    use kade_protocol::api::window::SplitDirection;
    use std::sync::Arc;

    for trace in include_str!("../fixtures/launch-recovery.tsv").lines() {
        let [boot, owner, live, known, accept]: [&str; 5] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let mut engine = Workspace::default();
        engine.update(&revision("1", 1, 50)).unwrap();
        let shell = engine.process("shell").unwrap();
        let previous = match known {
            "-" => None,
            "111" => Some(shell),
            "112" => Some(ProcessRef {
                process: engine.process("editor").unwrap().process,
                ..shell
            }),
            _ => panic!("invalid binding {trace}"),
        };
        let target = LaunchTarget::Split {
            anchor: crate::test_pane(1),
            direction: SplitDirection::Right,
            bounds: None,
        };
        let launch = engine
            .launch_pane(TAB, crate::test_pane(3), target)
            .unwrap();
        let Submission::Send(ready) = launch.submission else {
            panic!("expected immediate admission")
        };

        let mut next = WorkspaceSnapshot::clone(&revision(boot, 2, 50));
        next.windows[0].id = if owner == "1" { TAB } else { OTHER };
        next.validate().unwrap();
        engine.update(&Arc::new(next.into())).unwrap();
        if live == "false" {
            engine.disconnect();
        }

        let watch = engine.recover_viewer(ready.request(), "shell", previous);
        assert_eq!(watch.is_some(), accept == "true", "{trace}");
        if let Some(watch) = watch {
            assert_eq!(watch.process(), Some(shell), "{trace}");
        }
    }
}

#[test]
fn a_view_cannot_dispatch_another_views_launch_in_the_same_run() {
    let mut owner = Workspace::default();
    let mut other = Workspace::default();
    let snapshot = revision("1", 1, 50);
    owner.update(&snapshot).unwrap();
    other.update(&snapshot).unwrap();
    let (viewer, ready) = open(&mut owner);
    let host = Host::local("test".into(), || unreachable!());
    let Dispatch::Unclaimed(ready) = other.dispatch_structure(
        &host,
        ready,
        |_| panic!("a different view prepared this launch"),
        |_| unreachable!(),
    ) else {
        panic!("another view claimed this launch");
    };
    assert!(matches!(
        owner.dispatch_structure(&host, ready, |_| Geometry::INITIAL, |_| unreachable!()),
        Dispatch::Viewer
    ));
    let stream = viewer.register(
        "shell",
        || false,
        |reply| {
            let change = owner.complete(reply).unwrap();
            assert!(matches!(change.result, Err(Error::Canceled(_))));
            true
        },
    );
    assert!(stream.is_none());
    assert!(!owner.pending_write(OTHER));
}

fn registered_shell_before_catalog() -> (Workspace, ProcessRef) {
    let mut view = Workspace::default();
    let snapshot = revision("1", 1, 50);
    view.update(&snapshot).expect("initial catalog");
    let (_worker, ready) = open(&mut view);
    let mut process = view.process("shell").expect("original shell");
    process.block = "4".repeat(32).parse().expect("new block ID");
    process.process = "7".repeat(32).parse().expect("new process ID");
    let mut entry = view.tab(TAB).expect("original tab").clone();
    entry.id = OTHER;
    entry.focus.focused_block_id = process.block;
    entry.layout.blocks = vec![process.block];
    entry.layout.tree = TiledLayout::Pane { pane: 0 };
    let mut version = snapshot.catalog.version;
    version.revision += 2;
    view.complete(Reply::Registered {
        request: ready.request().clone(),
        entry,
        terminal: PaneBinding {
            pane: crate::test_pane(1),
            process,
        },
        version,
    })
    .expect("reply for the pending launch")
    .result
    .expect("registered shell");
    (view, process)
}

#[test]
fn a_new_tab_can_inherit_from_a_registered_shell_before_its_first_catalog() {
    let (mut view, process) = registered_shell_before_catalog();
    let target = |source| LaunchTarget::Window {
        session: SessionScope::Ungrouped,
        directory: LaunchDirectory::Inherit(source),
    };
    let next = "8".repeat(32).parse().unwrap();
    let mut replaced = process;
    replaced.process = view.process("shell").unwrap().process;
    assert!(matches!(
        view.launch_pane(next, crate::test_pane(2), target(replaced)),
        Err(Rejection::TabChanged)
    ));
    let _admitted = view
        .launch_pane(next, crate::test_pane(2), target(process))
        .expect("the registered shell is already running");

    view.update(&revision("1", 4, 50)).unwrap();
    let later = "9".repeat(32).parse().unwrap();
    assert!(matches!(
        view.launch_pane(later, crate::test_pane(3), target(process)),
        Err(Rejection::TabChanged)
    ));
}

#[test]
fn a_launch_receipt_cannot_override_a_different_session_or_an_exit() {
    let (mut view, process) = registered_shell_before_catalog();
    let next = "8".repeat(32).parse().unwrap();
    let target = |session| LaunchTarget::Window {
        session,
        directory: LaunchDirectory::Inherit(process),
    };
    let different = SessionScope::Named("9".repeat(32).parse().unwrap());
    assert!(matches!(
        view.launch_pane(next, crate::test_pane(2), target(different)),
        Err(Rejection::TabChanged)
    ));
    view.exited(process);
    assert!(matches!(
        view.launch_pane(next, crate::test_pane(2), target(SessionScope::Ungrouped)),
        Err(Rejection::TabChanged)
    ));
    assert!(!view.pending_write(next));
    view.update(&revision("1", 2, 50)).unwrap();
    assert!(matches!(
        view.launch_pane(next, crate::test_pane(2), target(SessionScope::Ungrouped)),
        Err(Rejection::TabChanged)
    ));
}

#[test]
fn a_window_cannot_inherit_a_directory_from_a_replaced_process() {
    let mut view = Workspace::default();
    view.update(&revision("1", 1, 50)).unwrap();
    let mut stale = view.process("shell").unwrap();
    stale.process = view.process("editor").unwrap().process;
    let target = LaunchTarget::Window {
        session: SessionScope::Ungrouped,
        directory: LaunchDirectory::Inherit(stale),
    };
    assert!(matches!(
        view.launch_pane(OTHER, crate::test_pane(1), target),
        Err(Rejection::TabChanged)
    ));
    assert!(!view.pending_write(OTHER));
}
