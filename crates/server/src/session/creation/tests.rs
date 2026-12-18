use super::{BuildTarget, Caller, Error, InitialWindow, SessionId, Sessions, WindowId, fresh_id};
use crate::admission::Admission;
use crate::persistence::Store;
use crate::session::launch::Launch;
use kade_config::Config;
use kade_protocol::api::block::{LaunchOptions, PaneSplit, PaneTarget};
use kade_protocol::api::session::{InitialLayout, InitialPane, SessionView};
use kade_protocol::api::window::{SplitAxis, SplitDirection, SplitRatio};
use kade_protocol::{ProcessRef, RequestId};
use kade_session::SessionScope;
use rusqlite::Connection;
use rustix::process::{Pid, test_kill_process};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{iter, thread};

const DEADLINE: Duration = Duration::from_secs(5);

fn window(id: WindowId) -> InitialWindow {
    InitialWindow::Terminal {
        id: Some(id),
        name: None,
        cwd: None,
        argv: None,
        options: LaunchOptions::default(),
    }
}

fn split(id: WindowId, second: InitialPane) -> InitialWindow {
    InitialWindow::Layout {
        id: Some(id),
        name: None,
        layout: two_panes(second),
    }
}

fn two_panes(second: InitialPane) -> InitialLayout {
    InitialLayout::Split {
        axis: SplitAxis::Horizontal,
        ratio: SplitRatio::HALF,
        first: Box::new(InitialLayout::Pane(InitialPane::default())),
        second: Box::new(InitialLayout::Pane(second)),
    }
}

fn layout_split(tab: WindowId, anchor: ProcessRef) -> BuildTarget {
    BuildTarget::Split {
        target: PaneSplit {
            id: tab,
            pane: "added-layout".into(),
            anchor: anchor.into(),
            direction: SplitDirection::Right,
            percent: None,
            bounds: None,
        },
        layout: two_panes(InitialPane::default()),
    }
}

const fn build(scope: SessionScope, window: InitialWindow) -> BuildTarget {
    BuildTarget::New {
        scope,
        window,
        inherit_from: None,
    }
}

#[test]
fn pending_creation_reserves_the_session_and_both_windows_and_terminals() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.workspace.max_sessions = kade_config::SessionLimit::new(2).unwrap();
    config.workspace.max_tabs = kade_config::HostTabLimit::new(2).unwrap();
    config.workspace.max_terminals = kade_config::TerminalLimit::new(3).unwrap();
    let host = Sessions::for_test(root.path(), config, None);
    let existing = host
        .create_session(Caller::Local, SessionId(fresh_id()), None, Vec::new())
        .unwrap();
    assert_eq!(existing.initial_windows, []);
    assert!(matches!(
        host.create_session(Caller::Device([1; 32]), existing.id, None, Vec::new()),
        Err(Error::Conflict("Session ID is reserved"))
    ));
    let id = SessionId(fresh_id());
    let first = WindowId(fresh_id());
    let second = WindowId(fresh_id());
    let windows = || vec![split(first, InitialPane::default()), window(second)];
    let (entered, starting) = flume::bounded(1);
    let (release, resume) = flume::bounded(1);

    let overflow = vec![
        split(first, InitialPane::default()),
        split(second, InitialPane::default()),
    ];
    let result = host.acquire_session(Caller::Local, id, None, overflow, |_, _| {
        panic!("capacity must be checked before starting a pane")
    });
    assert!(matches!(result, Err(Error::Limit("Workspace terminal"))));

    thread::scope(|scope| {
        let original = scope.spawn(|| {
            let mut acquired = 0;
            host.acquire_session(Caller::Local, id, None, windows(), |pane, scope| {
                acquired += 1;
                if acquired == 2 {
                    entered.send(()).unwrap();
                    resume.recv_timeout(DEADLINE).unwrap();
                }
                host.start_pane(pane, scope, None)
            })
        });
        starting.recv_timeout(DEADLINE).unwrap();

        let retry = scope.spawn(|| host.create_session(Caller::Local, id, None, windows()));
        assert!(matches!(
            host.create_session(Caller::Local, id, None, vec![window(first)]),
            Err(Error::Conflict(
                "Session ID was used with different arguments"
            ))
        ));
        assert!(matches!(
            host.create_session(Caller::Device([1; 32]), id, None, windows()),
            Err(Error::Conflict("Session ID is reserved"))
        ));
        assert!(matches!(
            host.create_session(Caller::Local, id, None, Vec::new()),
            Err(Error::Conflict(
                "Session ID was used with different arguments"
            ))
        ));
        assert!(matches!(
            host.create_session(Caller::Local, SessionId(fresh_id()), None, Vec::new()),
            Err(Error::Limit("Session"))
        ));

        check_competing_launches(&host, existing.id, second);
        assert!(matches!(
            host.inspect_session(id, &Admission::Local),
            Err(Error::Missing(_))
        ));
        assert_eq!(host.status(&Admission::Local).terminals, 0);
        host.rename_session(existing.id, "Available".into())
            .unwrap();
        let before = host.status(&Admission::Local).version;

        release.send(()).unwrap();
        let receipt = original.join().unwrap().unwrap();
        assert_eq!(retry.join().unwrap().unwrap(), receipt);
        assert!(matches!(
            host.create_session(Caller::Device([1; 32]), id, None, windows()),
            Err(Error::Conflict("Session ID is reserved"))
        ));
        assert_eq!(receipt.version.revision, before.revision + 1);
        assert_eq!(host.status(&Admission::Local).version, receipt.version);
        assert_eq!(host.status(&Admission::Local).terminals, 3);
        assert_eq!(receipt.initial_windows[0].terminals().count(), 2);
        assert_eq!(
            host.inspect_session(id, &Admission::Local).unwrap().windows,
            [first, second]
        );
    });
    host.delete_session(existing.id).unwrap();
    let empty = host
        .create_session(Caller::Local, SessionId(fresh_id()), None, Vec::new())
        .unwrap();
    assert_eq!(empty.initial_windows, []);
    assert_eq!(host.status(&Admission::Local).terminals, 3);
    host.shutdown(false);
}

fn check_competing_launches(host: &Arc<Sessions>, session: SessionId, claimed: WindowId) {
    let request = || Launch {
        caller: Caller::Local,
        id: RequestId(fresh_id()),
        cwd: None,
        argv: None,
        options: LaunchOptions::default(),
    };
    for (window, message) in [
        (claimed, "Window ID is already in use"),
        (WindowId(fresh_id()), "Host tab"),
    ] {
        let result = host.launch_pane(
            PaneTarget::NewWindow {
                id: window,
                session: Some(session),
                inherit_from: None,
            },
            request(),
            None,
        );
        assert!(
            matches!(result, Err(Error::Conflict(msg) | Error::Limit(msg)) if msg == message),
            "window {window} must fail with {message}: {result:?}"
        );
    }
    assert!(
        matches!(
            host.run_program(Some(session), request()),
            Err(Error::Limit("Workspace terminal"))
        ),
        "the pending panes must reserve all terminal slots"
    );
}

#[test]
fn failed_acquisition_and_save_stop_every_acquired_process() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("resume.sqlite3");
    let store = Store::for_test(Connection::open(&database).unwrap(), root.path()).unwrap();
    let db = Connection::open(database).unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), Some(store));
    let id = SessionId(fresh_id());
    let first = WindowId(fresh_id());
    let mut invalid = InitialPane::default();
    invalid
        .options
        .env
        .insert("KADE_SOCKET".into(), "reserved".into());
    let bad = InitialPane {
        argv: Some(
            vec![root.path().join("missing-program").to_str().unwrap().into()]
                .try_into()
                .expect("valid command for a missing executable"),
        ),
        ..InitialPane::default()
    };
    let before = host.status(&Admission::Local).version;

    db.execute_batch(
        "CREATE TRIGGER reject_create BEFORE INSERT ON workspaces
         BEGIN SELECT RAISE(ABORT, 'cannot save atomic session'); END;",
    )
    .unwrap();
    for (windows, acquired) in [
        (Vec::new(), 0),
        (vec![split(first, invalid)], 0),
        (vec![split(first, bad)], 1),
        (vec![split(first, InitialPane::default())], 2),
    ] {
        let mut pids = Vec::new();
        let result = host.acquire_session(Caller::Local, id, None, windows, |pane, scope| {
            let pending = host.start_pane(pane, scope, None)?;
            let pid = Pid::from_raw(i32::try_from(pending.process().pid).unwrap()).unwrap();
            test_kill_process(pid).unwrap();
            pids.push(pid);
            Ok(pending)
        });
        result.unwrap_err();
        assert_eq!(pids.len(), acquired);
        assert_eq!(host.status(&Admission::Local).version, before);
        assert_eq!(host.list_sessions(true), Vec::<SessionView>::new());
        assert_eq!(host.status(&Admission::Local).terminals, 0);
        wait_for_exit(&pids);
    }
    db.execute_batch("DROP TRIGGER reject_create").unwrap();
    let receipt = host
        .create_session(
            Caller::Local,
            id,
            None,
            vec![split(first, InitialPane::default())],
        )
        .unwrap();
    assert_eq!(receipt.version.revision, before.revision + 1);
    host.shutdown(false);
}

#[test]
fn pending_build_reserves_the_window_and_all_panes_until_commit() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.workspace.max_tabs = kade_config::HostTabLimit::new(1).unwrap();
    config.workspace.max_terminals = kade_config::TerminalLimit::new(2).unwrap();
    let host = Sessions::for_test(root.path(), config, None);
    let id = SessionId(fresh_id());
    let scope = SessionScope::Named(id);
    host.create_session(Caller::Local, id, None, Vec::new())
        .unwrap();
    let before = host.status(&Admission::Local).version;
    let key = RequestId(fresh_id());
    let tab = WindowId(fresh_id());
    let layout = || build(scope, split(tab, InitialPane::default()));
    let (entered, starting) = flume::bounded(1);
    let (release, resume) = flume::bounded(1);

    thread::scope(|threads| {
        let original = threads.spawn(|| {
            let mut acquired = 0;
            host.acquire_window(Caller::Local, key, layout(), |pane, scope| {
                let pending = host.start_pane(pane, scope, None)?;
                acquired += 1;
                if acquired == 2 {
                    entered.send(()).unwrap();
                    resume.recv_timeout(DEADLINE).unwrap();
                }
                Ok(pending)
            })
        });
        starting.recv_timeout(DEADLINE).unwrap();

        let retry = threads.spawn(|| host.build_window(Caller::Local, key, layout()));
        assert!(matches!(
            host.build_window(Caller::Local, key, build(scope, window(tab))),
            Err(Error::RequestConflict)
        ));
        assert!(matches!(
            host.build_window(Caller::Device([1; 32]), key, layout()),
            Err(Error::Conflict("Window ID is already in use"))
        ));
        check_competing_launches(&host, id, tab);
        assert!(matches!(host.delete_session(id), Err(Error::Conflict(_))));
        assert!(matches!(
            host.inspect_window(tab),
            Err(Error::Missing("window"))
        ));
        assert_eq!(host.status(&Admission::Local).version, before);
        assert_eq!(host.status(&Admission::Local).terminals, 0);

        release.send(()).unwrap();
        let receipt = original.join().unwrap().unwrap();
        assert_eq!(retry.join().unwrap().unwrap(), receipt);
        assert_eq!(receipt.version.revision, before.revision + 1);
        assert_eq!(host.status(&Admission::Local).version, receipt.version);
        assert_eq!(host.status(&Admission::Local).terminals, 2);
        assert_eq!(host.inspect_window(tab).unwrap().layout.blocks.len(), 2);
    });
    host.shutdown(false);
}

#[test]
fn failed_window_build_stops_acquired_processes_and_leaves_no_window() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("resume.sqlite3");
    let store = Store::for_test(Connection::open(&database).unwrap(), root.path()).unwrap();
    let db = Connection::open(database).unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), Some(store));
    let key = RequestId(fresh_id());
    let tab = WindowId(fresh_id());
    let scope = SessionScope::Ungrouped;
    let before = host.status(&Admission::Local).version;
    let missing = InitialPane {
        argv: Some(
            vec![root.path().join("missing").to_str().unwrap().into()]
                .try_into()
                .unwrap(),
        ),
        ..InitialPane::default()
    };
    db.execute_batch(
        "CREATE TRIGGER reject_build BEFORE INSERT ON workspaces
         BEGIN SELECT RAISE(ABORT, 'cannot save window build'); END;",
    )
    .unwrap();

    for (last, acquired) in [(missing, 2), (InitialPane::default(), 3)] {
        let mut window = split(tab, InitialPane::default());
        let InitialWindow::Layout {
            layout: InitialLayout::Split { second, .. },
            ..
        } = &mut window
        else {
            panic!("expected split layout");
        };
        **second = InitialLayout::Split {
            axis: SplitAxis::Vertical,
            ratio: SplitRatio::HALF,
            first: Box::new(InitialLayout::Pane(InitialPane::default())),
            second: Box::new(InitialLayout::Pane(last)),
        };
        let mut pids = Vec::new();
        host.acquire_window(Caller::Local, key, build(scope, window), |pane, scope| {
            let pending = host.start_pane(pane, scope, None)?;
            let pid = Pid::from_raw(i32::try_from(pending.process().pid).unwrap()).unwrap();
            test_kill_process(pid).unwrap();
            pids.push(pid);
            Ok(pending)
        })
        .unwrap_err();
        assert_eq!(pids.len(), acquired);
        assert_eq!(host.status(&Admission::Local).version, before);
        assert_eq!(host.status(&Admission::Local).terminals, 0);
        assert!(matches!(
            host.inspect_window(tab),
            Err(Error::Missing("window"))
        ));
        wait_for_exit(&pids);
    }

    db.execute_batch("DROP TRIGGER reject_build").unwrap();
    let receipt = host
        .build_window(
            Caller::Local,
            key,
            build(scope, split(tab, InitialPane::default())),
        )
        .unwrap();
    assert_eq!(receipt.version.revision, before.revision + 1);
    host.shutdown(false);
}

#[test]
fn split_save_failure_releases_children_and_exact_retry_commits_once() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("resume.sqlite3");
    let store = Store::for_test(Connection::open(&database).unwrap(), root.path()).unwrap();
    let db = Connection::open(database).unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), Some(store));
    let tab = WindowId(fresh_id());
    let created = host
        .create_session(
            Caller::Local,
            SessionId(fresh_id()),
            None,
            vec![window(tab)],
        )
        .unwrap();
    let anchor = created.initial_windows[0].terminal.process;
    let original = host.inspect_window(tab).unwrap();
    let snapshot = || -> String {
        db.query_row("SELECT snapshot FROM workspaces", [], |row| row.get(0))
            .unwrap()
    };
    let saved = snapshot();
    let key = RequestId(fresh_id());
    let build = || layout_split(tab, anchor);

    db.execute_batch(
        "CREATE TRIGGER reject_split BEFORE INSERT ON workspaces
         BEGIN SELECT RAISE(ABORT, 'cannot save split'); END;",
    )
    .unwrap();
    let mut pids = Vec::new();
    let result = host.acquire_window(Caller::Local, key, build(), |pane, scope| {
        let pending = host.start_pane(pane, scope, None)?;
        let pid = Pid::from_raw(i32::try_from(pending.process().pid).unwrap()).unwrap();
        test_kill_process(pid).unwrap();
        pids.push(pid);
        Ok(pending)
    });
    assert!(matches!(result, Err(Error::Store(_))), "{result:?}");
    assert_eq!(pids.len(), 2);
    wait_for_exit(&pids);
    assert_eq!(host.status(&Admission::Local).version, created.version);
    assert_eq!(host.status(&Admission::Local).terminals, 1);
    assert_eq!(host.inspect_window(tab).unwrap(), original);
    assert_eq!(snapshot(), saved);

    db.execute_batch("DROP TRIGGER reject_split").unwrap();
    let receipt = host.build_window(Caller::Local, key, build()).unwrap();
    assert_eq!(receipt.version.revision, created.version.revision + 1);
    assert_eq!(receipt.session, SessionScope::Named(created.id));
    assert_eq!(receipt.window.terminals().count(), 2);
    let blocks: Vec<_> = iter::once(anchor.block)
        .chain(receipt.window.terminals().map(|pane| pane.process.block))
        .collect();
    assert_eq!(host.inspect_window(tab).unwrap().layout.blocks, blocks);
    assert_ne!(snapshot(), saved);

    host.rename_tab(tab, Some("Renamed after split".into()))
        .unwrap();
    let current = host.status(&Admission::Local).version;
    assert_eq!(
        host.build_window(Caller::Local, key, build()).unwrap(),
        receipt
    );
    assert_eq!(host.status(&Admission::Local).version, current);
    assert_eq!(host.status(&Admission::Local).terminals, 3);
    host.shutdown(false);
}

#[test]
fn pending_layout_split_rejects_a_target_that_changes_session() {
    let root = tempfile::tempdir().unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), None);
    let session = SessionId(fresh_id());
    let tab = WindowId(fresh_id());
    let first = host
        .create_session(Caller::Local, session, None, vec![window(tab)])
        .unwrap();
    let anchor = first.initial_windows[0].terminal.process;
    let key = RequestId(fresh_id());
    let build = || layout_split(tab, anchor);
    let mut pids = Vec::new();
    let result = host.acquire_window(Caller::Local, key, build(), |pane, scope| {
        let pending = host.start_pane(pane, scope, None)?;
        pids.push(Pid::from_raw(i32::try_from(pending.process().pid).unwrap()).unwrap());
        if pids.len() == 2 {
            host.transfer_windows(&[tab], None)?;
        }
        Ok(pending)
    });
    assert!(matches!(
        result,
        Err(Error::Stale("Split target changed session"))
    ));
    assert_eq!(pids.len(), 2);
    wait_for_exit(&pids);
    let before = host.status(&Admission::Local);
    assert_eq!(before.terminals, 1);
    assert_eq!(
        host.inspect_window(tab).unwrap().layout.blocks,
        [anchor.block]
    );
    let receipt = host.build_window(Caller::Local, key, build()).unwrap();
    assert_eq!(receipt.session, SessionScope::Ungrouped);
    assert_eq!(receipt.version.revision, before.version.revision + 1);
    assert_eq!(
        host.build_window(Caller::Local, key, build()).unwrap(),
        receipt
    );
    drop(
        host.build_window(Caller::Device([1; 32]), key, build())
            .unwrap_err(),
    );
    assert_eq!(host.status(&Admission::Local).version, receipt.version);
    host.shutdown(false);
}

#[test]
fn stopping_after_acquisition_cancels_the_whole_layout() {
    let root = tempfile::tempdir().unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), None);
    let id = SessionId(fresh_id());
    let window = split(WindowId(fresh_id()), InitialPane::default());
    let before = host.status(&Admission::Local).version;
    let mut pids = Vec::new();
    let result = host.acquire_session(Caller::Local, id, None, vec![window], |pane, scope| {
        let pending = host.start_pane(pane, scope, None)?;
        let pid = Pid::from_raw(i32::try_from(pending.process().pid).unwrap()).unwrap();
        test_kill_process(pid).unwrap();
        pids.push(pid);
        if pids.len() == 2 {
            host.prepare_shutdown()?;
        }
        Ok(pending)
    });
    assert!(matches!(result, Err(Error::Stopping)));
    assert_eq!(host.status(&Admission::Local).version, before);
    assert_eq!(host.list_sessions(true), Vec::<SessionView>::new());
    assert_eq!(host.status(&Admission::Local).terminals, 0);
    wait_for_exit(&pids);
}

fn wait_for_exit(pids: &[Pid]) {
    let start = Instant::now();
    while pids.iter().any(|&pid| test_kill_process(pid).is_ok()) {
        assert!(
            start.elapsed() < DEADLINE,
            "unpublished processes still exist: {pids:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
