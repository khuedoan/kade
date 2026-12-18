use super::{Caller, Launch};
use crate::admission::Admission;
use crate::session::Sessions;
use crate::session::close_replay::CloseAttempt;
use crate::session::undo::UndoOwner;
use crate::{Error, fresh_id};
use kade_config::Config;
use kade_protocol::api::block::{LaunchOptions, PaneTarget};
use kade_protocol::api::session::{CloseTarget, SessionClose, SessionCloseGuard, UndoSelector};
use kade_protocol::{CloseId, RequestId, SessionId, WindowId};
use kade_session::validation::CatalogError;
use std::time::Duration;
use std::{fs, thread};

const DEADLINE: Duration = Duration::from_secs(5);

fn request(id: u8, script: &str) -> Launch {
    Launch {
        caller: Caller::Local,
        id: RequestId::new([id; 16]).expect("nonzero test request ID"),
        cwd: None,
        argv: Some(
            vec!["/bin/sh".into(), "-c".into(), script.to_owned()]
                .try_into()
                .expect("shell command"),
        ),
        options: LaunchOptions::default(),
    }
}

const fn window(session: SessionId, id: WindowId) -> PaneTarget {
    PaneTarget::NewWindow {
        id,
        session: Some(session),
        inherit_from: None,
    }
}

#[test]
fn a_pending_launch_reserves_one_slot_without_blocking_another_session() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.workspace.max_terminals = kade_config::TerminalLimit::new(3).unwrap();
    config.workspace.max_tabs_per_session = kade_config::SessionTabLimit::new(1).unwrap();
    let host = Sessions::for_test(root.path(), config, None);
    let create = |name: &str| {
        host.create_session(
            Caller::Local,
            SessionId(fresh_id()),
            Some(name.into()),
            Vec::new(),
        )
        .unwrap()
    };
    let a = create("Front");
    let b = create("Back");
    let first = WindowId(fresh_id());
    let (entered, stalled) = flume::bounded(1);
    let (release, resume) = flume::bounded(1);
    let target = || window(a.id, first);
    let launch = || request(1, "read value");

    thread::scope(|scope| {
        let original = scope.spawn(|| {
            host.acquire_pane(target(), launch(), None, |plan, server| {
                entered.send(()).unwrap();
                resume
                    .recv_timeout(DEADLINE)
                    .expect("another session must stay usable");
                plan.acquire(server)
            })
        });
        stalled.recv_timeout(DEADLINE).unwrap();

        assert!(!host.try_reload(Config::default()).unwrap());
        let retry = scope.spawn(|| host.launch_pane(target(), launch(), None));
        assert!(matches!(
            host.launch_pane(target(), request(1, "exit"), None),
            Err(Error::RequestConflict)
        ));
        assert!(matches!(
            host.launch_pane(target(), request(2, "exit"), None),
            Err(Error::Conflict(_))
        ));
        assert!(matches!(
            host.launch_pane(window(a.id, WindowId(fresh_id())), request(2, "exit"), None),
            Err(Error::Limit("Session tab"))
        ));
        assert!(matches!(host.delete_session(a.id), Err(Error::Conflict(_))));
        assert_eq!(
            host.inspect_session(a.id, &Admission::Local)
                .unwrap()
                .windows,
            Vec::<WindowId>::new()
        );

        let job = host.run_program(Some(b.id), launch()).unwrap();
        let tab = WindowId(fresh_id());
        let result = root.path().join("result");
        let mut other = request(3, r#"IFS= read -r line; printf '%s' "$line" > "$OUTPUT""#);
        other
            .options
            .env
            .insert("OUTPUT".into(), result.to_str().unwrap().into());
        let opened = host.launch_pane(window(b.id, tab), other, None).unwrap();
        host.rename_tab(tab, Some("Available".into())).unwrap();
        assert_eq!(host.inspect_window(tab).unwrap().layout.name, "Available");
        assert!(matches!(
            host.run_program(None, request(4, "exit")),
            Err(Error::Limit(_))
        ));
        assert!(matches!(
            host.launch_pane(window(b.id, WindowId(fresh_id())), request(5, "exit"), None),
            Err(Error::Limit(_))
        ));

        let shell = host.visible_terminal(opened.terminal.process).unwrap();
        shell.send(b"ready\r".to_vec()).unwrap();
        assert_eq!(shell.exit_status().wait(DEADLINE), Some(0));
        assert_eq!(fs::read(result).unwrap(), b"ready");

        release.send(()).unwrap();
        let placed = original.join().unwrap().unwrap();
        assert_eq!(retry.join().unwrap().unwrap(), placed);
        assert!(host.try_reload(Config::default()).unwrap());
        assert_ne!(job.binding.process, placed.terminal.process);
        assert_eq!(
            host.run_program(Some(b.id), launch()).unwrap().binding,
            job.binding
        );

        host.rename_tab(first, Some("Changed after launch".into()))
            .unwrap();
        assert!(host.status(&Admission::Local).version.revision > placed.version.revision);
        assert_eq!(host.launch_pane(target(), launch(), None).unwrap(), placed);
        assert_eq!(
            host.inspect_session(a.id, &Admission::Local)
                .unwrap()
                .windows,
            [first]
        );
    });

    host.shutdown(false);
}

#[test]
fn closing_the_target_during_startup_cancels_the_process_without_a_receipt() {
    let root = tempfile::tempdir().unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), None);
    let session = host
        .create_session(Caller::Local, SessionId(fresh_id()), None, Vec::new())
        .unwrap();
    let id = WindowId(fresh_id());
    let owner = UndoOwner {
        caller: Caller::Local,
        client: None,
    };
    let target = || window(session.id, id);
    let start = || request(1, "read value");
    let result = host.acquire_pane(target(), start(), None, |plan, server| {
        let pending = plan.acquire(server)?;
        let selection = SessionClose {
            id: session.id,
            close: CloseId(fresh_id()),
            at: host.status(&Admission::Local).version,
        };
        host.close_selection(CloseAttempt::session(
            owner,
            selection,
            SessionCloseGuard::Membership,
        ))?;
        Ok(pending)
    });
    assert!(matches!(result, Err(Error::RestoreSession(_))));
    assert_eq!(host.status(&Admission::Local).terminals, 0);
    let close = host.resolve_undo(owner, UndoSelector::Latest).unwrap();
    host.undo_close(owner, CloseTarget::Resolved(close))
        .unwrap();
    let placed = host.launch_pane(target(), start(), None).unwrap();
    assert_eq!(host.status(&Admission::Local).version, placed.version);
    assert_eq!(host.inspect_window(id).unwrap(), placed.destination);
    host.shutdown(false);
}

#[test]
fn a_placement_with_the_wrong_owner_cannot_publish() {
    let root = tempfile::tempdir().unwrap();
    let host = Sessions::for_test(root.path(), Config::default(), None);
    let session = host
        .create_session(Caller::Local, SessionId(fresh_id()), None, Vec::new())
        .unwrap();
    let id = WindowId(fresh_id());
    let opened = host
        .launch_pane(window(session.id, id), request(1, "read value"), None)
        .unwrap();

    let rejected = host.transact(|edit, _| {
        let mut tab = opened.destination.clone();
        tab.session = None;
        edit.replace_windows(vec![tab]);
        Ok(())
    });
    assert!(matches!(
        rejected,
        Err(Error::Catalog(CatalogError::WrongOwner))
    ));
    assert_eq!(host.status(&Admission::Local).version, opened.version);
    assert_eq!(host.inspect_window(id).unwrap(), opened.destination);
    host.visible_terminal(opened.terminal.process).unwrap();
    host.shutdown(false);
}
