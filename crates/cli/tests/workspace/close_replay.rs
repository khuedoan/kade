use super::undo::set_undo_period;
use crate::fixture::{self, Host};
use kade_client::api::{close_id, window_id};
use kade_protocol::api::catalog::{CatalogVersion, RestoreReceipt};
use kade_protocol::api::request::{
    ApiRequest, ClientRequest, ServerRequest, SessionRequest, WindowRequest,
};
use kade_protocol::api::session::{
    CloseTarget, ClosedSession, SessionClose, SessionCloseGuard, SessionCreateReceipt, UndoSelector,
};
use kade_protocol::api::window::{SplitAxis, WindowCloseGuard, WindowContents, WindowView};
use kade_protocol::{ClientId, CloseId, SessionId, WindowId, frame};
use rusqlite::Connection;
use serde_json::Value;
use std::os::unix::net::UnixStream;
use std::slice::from_ref;
use std::thread;
use std::time::{Duration, Instant};

fn tab(host: &Host) -> WindowView {
    host.json(&["window", "new", "--focus=false"])
}

fn session_close(host: &Host, id: SessionId) -> SessionClose {
    SessionClose {
        id,
        close: close_id(),
        at: host.version(),
    }
}

fn close_session(selection: SessionClose, client: Option<ClientId>) -> ApiRequest {
    ApiRequest::Session(SessionRequest::close(selection, client))
}

fn close_session_by_id(selection: SessionClose) -> ApiRequest {
    ApiRequest::Session(SessionRequest::close_with_guard(
        selection,
        None,
        SessionCloseGuard::Selection,
    ))
}

fn close_tabs(
    at: CatalogVersion,
    close: CloseId,
    client: Option<ClientId>,
    selection: Vec<WindowId>,
) -> ApiRequest {
    ApiRequest::Window(WindowRequest::Close {
        guard: WindowCloseGuard::Selection,
        at,
        close,
        client,
        selection,
    })
}

fn undo(target: CloseTarget, client: Option<ClientId>) -> ApiRequest {
    ApiRequest::Client(ClientRequest::UndoClose { target, client })
}

fn receipt(host: &Host, undo: &ApiRequest) -> RestoreReceipt {
    let [receipt] = fixture::read_records(fixture::send(&host.socket, undo))
        .unwrap()
        .try_into()
        .expect("one Undo receipt");
    receipt
}

fn failure(host: &Host, request: &ApiRequest) -> String {
    fixture::read_records::<Value>(fixture::send(&host.socket, request)).unwrap_err()
}

#[test]
fn latest_undo_replays_the_lost_reply_and_leaves_the_next_close_held() {
    let host = Host::new();
    let older = tab(&host);
    let newer = tab(&host);
    host.edit(&fixture::close_tab(&host.socket, newer.id));

    let closed = host.version();
    let undo = fixture::resolve_undo(&host, None, UndoSelector::Latest).unwrap();
    assert_eq!(host.version(), closed);
    host.edit(&fixture::close_tab(&host.socket, older.id));
    let closed = host.version();
    drop(fixture::send(&host.socket, &undo));
    let commit = fixture::wait_for("Undo commit after the lost reply", || {
        let current = host.version();
        (current.revision == closed.revision + 1).then_some(current)
    });

    let replay = receipt(&host, &undo);
    assert_eq!(replay.version, commit);
    let [restored] = &replay.windows[..] else {
        panic!("Expected one restored window");
    };
    assert_eq!(restored.id, newer.id);
    assert_eq!(restored.layout, newer.layout);
    assert_eq!(receipt(&host, &undo), replay);
    assert_eq!(host.version(), commit);
    let next = host.undo(&["undo"]);
    assert_eq!(next.id, older.id);
    assert_eq!(next.layout, older.layout);
    assert!(fixture::resolve_undo(&host, None, UndoSelector::Latest).is_err());
}

#[test]
fn window_undo_replays_its_group_and_rejects_a_later_close_of_that_window() {
    let host = Host::new();
    let first = tab(&host);
    let second = tab(&host);
    let selector = UndoSelector::Window(first.id);
    assert!(fixture::resolve_undo(&host, None, selector).is_err());
    let close = |windows| close_tabs(host.version(), close_id(), None, windows);
    host.edit(&close(vec![first.id, second.id]));

    let by_window = fixture::resolve_undo(&host, None, selector).unwrap();
    let whole_group = fixture::resolve_undo(&host, None, UndoSelector::Latest).unwrap();
    let closed = host.version();
    drop(fixture::send(&host.socket, &by_window));
    let commit = fixture::wait_for("window Undo commit after the lost reply", || {
        let current = host.version();
        (current.revision == closed.revision + 1).then_some(current)
    });
    assert_eq!(receipt(&host, &by_window).windows, from_ref(&first));
    let group = receipt(&host, &whole_group);
    assert_eq!(group.version, commit);
    assert_eq!(group.windows, [first.clone(), second]);

    host.edit(&close(vec![first.id]));
    let closed_again = host.version();
    host.reject(&by_window);
    host.reject(&whole_group);
    assert_eq!(host.version(), closed_again);
    assert_eq!(host.undo(&["window", "undo", &first.id.to_string()]), first);
}

#[test]
fn resolved_undo_cannot_restore_a_close_on_another_run() {
    let host = Host::new();
    let id = window_id();
    let tab = host.tab(&fixture::new_tab(id));
    host.edit(&fixture::close_tab(&host.socket, tab.id));
    let old = fixture::resolve_undo(&host, None, UndoSelector::Window(id)).unwrap();
    let old_close = host.version();

    let host = host.restart();
    let tab = host.tab(&fixture::new_tab(id));
    host.edit(&fixture::close_tab(&host.socket, tab.id));
    let new_close = host.version();
    assert_ne!(old_close.epoch, new_close.epoch);
    assert_eq!(old_close.revision, new_close.revision);
    host.reject(&old);
    assert_eq!(host.version(), new_close);
    assert_eq!(host.undo(&["undo"]), tab);
}

fn next_event(events: &mut UnixStream) -> Value {
    loop {
        match frame::read_frame(events).unwrap() {
            (b'h', _) => (),
            (b'm', start) => {
                return serde_json::from_slice(&frame::read_message(events, start).unwrap())
                    .unwrap();
            }
            other => panic!("unexpected event frame {other:?}"),
        }
    }
}

#[test]
fn close_receipts_keep_the_original_reservation() {
    for seconds in [0, 3] {
        let runtime = fixture::private_runtime();
        set_undo_period(runtime.path(), seconds);
        let host = Host::start(runtime);
        let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
        let selection = session_close(&host, work.id);
        let ask =
            |command| fixture::read_close_receipt(fixture::send(&host.socket, command)).unwrap();

        let session = close_session(selection, None);
        let committed_session = ask(&session);
        assert_eq!(committed_session.close, selection.close);
        assert_eq!(committed_session.version.epoch, selection.at.epoch);
        assert_eq!(
            committed_session.version.revision,
            selection.at.revision + 1
        );
        let window = tab(&host);
        let pane = tab(&host);
        let process = host.process(&host.name(pane.layout.blocks[0]));
        let id = close_id();
        let windows = close_tabs(host.version(), id, None, vec![window.id]);
        let committed_windows = ask(&windows);
        assert_eq!(committed_windows.close, id);
        assert!(host.version().observes(&committed_windows.version));
        assert!(committed_windows.version.revision > committed_session.version.revision);
        let block_close = close_id();
        let panes = ApiRequest::Window(WindowRequest::CloseBlocks {
            client: None,
            source: pane.id,
            terminals: vec![process],
            close: block_close,
            at: host.version(),
        });
        let committed_panes = ask(&panes);
        assert_eq!(committed_panes.close, block_close);
        assert!(host.version().observes(&committed_panes.version));
        assert!(committed_panes.version.revision > committed_windows.version.revision);

        let after_closes = Instant::now();
        for record in [committed_session, committed_windows, committed_panes] {
            assert_eq!(record.undo_before_ms.is_some(), seconds > 0);
        }
        if seconds > 0 {
            thread::sleep(Duration::from_millis(100));
            let replay_start = Instant::now();
            let replay = ask(&panes);
            assert_eq!(replay.version, committed_panes.version);
            let offset = replay.undo_before_ms.expect("live pane hold").get();
            assert!(
                replay_start + Duration::from_millis(offset)
                    <= after_closes + Duration::from_secs(seconds.into()),
                "the replay moved the original deadline"
            );
            receipt(&host, &undo(CloseTarget::Selection(id), None));
            assert_eq!(ask(&windows).undo_before_ms, None);
            assert_eq!(ask(&windows).version, committed_windows.version);
            thread::sleep(
                (after_closes + Duration::from_secs(seconds.into()))
                    .saturating_duration_since(Instant::now()),
            );
        }
        for (command, committed) in [
            (&session, committed_session),
            (&windows, committed_windows),
            (&panes, committed_panes),
        ] {
            let replay = ask(command);
            assert_eq!(replay.close, committed.close);
            assert_eq!(replay.version, committed.version);
            assert_eq!(replay.undo_before_ms, None);
        }
    }
}

#[test]
fn a_tab_review_matches_every_owner_and_process_before_the_first_close_only() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let first = tab(&host);
    let second = tab(&host);
    let other = tab(&host);
    let close = close_id();
    let (catalog, _) = fixture::observe(&host.socket)();
    let contents = |window: &WindowView| {
        let terminal = catalog.terminal(window.layout.blocks[0]).unwrap();
        WindowContents {
            session: window.session,
            terminals: vec![terminal.process(catalog.version.epoch)],
        }
    };
    let selection = [second.id, first.id];
    let reviewed = |guard| {
        ApiRequest::Window(WindowRequest::Close {
            selection: selection.to_vec(),
            guard: WindowCloseGuard::Contents(guard),
            at: catalog.version,
            client: None,
            close,
        })
    };
    let targets = [(first.id, contents(&first)), (second.id, contents(&second))];
    let mut missing = targets.clone();
    missing[1] = (other.id, contents(&other));
    host.reject(&reviewed(missing.into()));
    let mut changed = targets.clone();
    changed[1].1.terminals[0].process = contents(&other).terminals[0].process;
    host.reject(&reviewed(changed.into()));
    assert_eq!(host.version(), catalog.version);

    let transfer = |session| {
        host.edit(&ApiRequest::Window(WindowRequest::Transfer {
            selection: vec![first.id],
            session,
        }));
    };
    transfer(Some(session.id));
    let moved = host.version();
    let request = reviewed(targets.into());
    host.reject(&request);
    assert_eq!(host.version(), moved);

    transfer(None);
    let before = host.version();
    drop(fixture::send(&host.socket, &request));
    fixture::wait_for("both reviewed tabs close before the retry", || {
        let (_, windows) = fixture::observe(&host.socket)();
        matches!(&windows[..], [remaining] if remaining.id == other.id).then_some(())
    });
    host.edit(&request);
    assert_eq!(host.version().revision, before.revision + 1);
    let restored = receipt(&host, &undo(CloseTarget::Selection(close), None));
    host.edit(&request);
    assert_eq!(host.version(), restored.version);
    let (_, windows) = fixture::observe(&host.socket)();
    assert_eq!(
        windows.iter().map(|window| window.id).collect::<Vec<_>>(),
        [first.id, second.id, other.id]
    );
}

#[test]
fn a_reviewed_close_replays_only_with_its_original_guard() {
    let host = Host::new();
    let window = tab(&host);
    let at = host.version();
    let close = close_id();
    let reviewed = ApiRequest::Window(WindowRequest::Close {
        guard: WindowCloseGuard::Catalog,
        at,
        close,
        client: None,
        selection: vec![window.id],
    });
    host.edit(&reviewed);
    let closed = host.version();
    host.edit(&reviewed);
    let changed = close_tabs(at, close, None, vec![window.id]);
    assert!(failure(&host, &changed).contains("already in use"));
    assert_eq!(host.version(), closed);

    let restored = receipt(&host, &undo(CloseTarget::Selection(close), None));
    host.edit(&reviewed);
    assert_eq!(host.version(), restored.version);
    assert!(fixture::catalog_tab(&host.socket, window.id).is_some());
}

#[test]
fn independent_closes_can_share_a_catalog_revision() {
    let host = Host::new();
    let first = tab(&host);
    let second = tab(&host);
    let at = host.version();
    let first_client = Some(ClientId(window_id().0));
    let second_client = Some(ClientId(window_id().0));
    let close = close_id();
    let pending = close_tabs(at, close, first_client, vec![first.id]);

    host.edit(&close_tabs(at, close_id(), second_client, vec![second.id]));
    host.edit(&pending);
    let closed = host.version();
    assert_eq!(closed.revision, at.revision + 2);
    assert!(fixture::catalog_tab(&host.socket, first.id).is_none());
    assert!(fixture::catalog_tab(&host.socket, second.id).is_none());

    let restored = receipt(&host, &undo(CloseTarget::Selection(close), first_client));
    host.edit(&pending);
    assert_eq!(host.version(), restored.version);
    assert!(fixture::catalog_tab(&host.socket, first.id).is_some());
    assert!(fixture::catalog_tab(&host.socket, second.id).is_none());
}

#[test]
fn lost_tab_close_and_undo_replies_replay_without_an_edit() {
    let host = Host::new();
    let first = tab(&host);
    let unrelated = tab(&host);
    let last = tab(&host);
    let mut catalog = fixture::observe(&host.socket);
    let (before, windows) = catalog();
    let client = Some(ClientId(window_id().0));
    let other = Some(ClientId(window_id().0));
    let id = close_id();
    let selection = vec![last.id, first.id];
    let close = close_tabs(before.version, id, client, selection.clone());
    let restore = undo(CloseTarget::Selection(id), client);
    let restore_other = undo(CloseTarget::Selection(id), other);
    let mut events = fixture::send(
        &host.socket,
        &ApiRequest::Server(ServerRequest::Events { ports: None }),
    );
    assert_eq!(frame::read_frame(&mut events).unwrap(), (b'r', vec![]));

    drop(fixture::send(&host.socket, &close));
    let (closed, remaining) = catalog();
    assert_eq!(closed.version.revision, before.version.revision + 1);
    assert_eq!(
        remaining.iter().map(|tab| tab.id).collect::<Vec<_>>(),
        [unrelated.id]
    );
    for _ in 0..2 {
        assert_eq!(next_event(&mut events)["kind"], "pane_closed");
    }
    host.run(&["api", "request", &serde_json::to_string(&close).unwrap()]);
    host.edit(&close_tabs(
        before.version,
        id,
        client,
        vec![first.id, last.id],
    ));
    for conflict in [
        close_tabs(before.version, id, other, selection),
        close_tabs(before.version, id, client, vec![unrelated.id]),
        close_tabs(closed.version, id, client, vec![last.id, first.id]),
    ] {
        assert!(failure(&host, &conflict).contains("already in use"));
    }
    host.reject(&restore_other);
    assert_eq!(host.version(), closed.version);

    drop(fixture::send(&host.socket, &restore));
    let (restored, reopened) = catalog();
    assert_eq!(reopened, windows);
    assert_eq!(restored.version.revision, closed.version.revision + 1);
    for _ in 0..2 {
        assert_eq!(next_event(&mut events)["kind"], "pane_restored");
    }
    let replay = receipt(&host, &restore);
    assert_eq!(replay.version, restored.version);
    assert_eq!(replay.windows, [reopened[0].clone(), reopened[2].clone()]);
    host.reject(&restore_other);
    host.edit(&close);
    assert_eq!(host.version(), restored.version);

    let later = close_id();
    host.edit(&close_tabs(restored.version, later, client, vec![first.id]));
    let (later_closed, _) = catalog();
    assert_eq!(later_closed.version.revision, restored.version.revision + 1);
    let event = next_event(&mut events);
    assert_eq!(event["kind"], "pane_closed");
    assert_eq!(
        event["process"]["block"],
        first.layout.blocks[0].to_string()
    );
    host.reject(&restore);
    host.edit(&close);
    assert_eq!(host.version(), later_closed.version);
    receipt(&host, &undo(CloseTarget::Selection(later), client));
    host.reject(&restore);
    host.edit(&close);
    assert_eq!(fixture::observe(&host.socket)().1, windows);
}

#[test]
fn lost_pane_replies_replay_only_the_exact_process_selection() {
    let host = Host::new();
    let created = tab(&host);
    let anchor = host.process(&host.name(created.layout.blocks[0]));
    host.tab(&fixture::split(
        created.id,
        "build",
        anchor,
        SplitAxis::Horizontal,
    ));
    let split = fixture::catalog_tab(&host.socket, created.id).unwrap();
    let second = host.process(&host.name(split.layout.blocks[1]));
    host.tab(&fixture::split(
        created.id,
        "logs",
        second,
        SplitAxis::Vertical,
    ));
    let mut catalog = fixture::observe(&host.socket);
    let (before, windows) = catalog();
    let [build, logs] = ["build", "logs"].map(|name| before.process(name).unwrap());
    let id = close_id();
    let close = |source, terminals| {
        ApiRequest::Window(WindowRequest::CloseBlocks {
            source,
            terminals,
            at: before.version,
            close: id,
            client: None,
        })
    };
    let exact = close(created.id, vec![build, logs]);
    drop(fixture::send(&host.socket, &exact));
    let (closed, remaining) = catalog();
    assert_eq!(closed.version.revision, before.version.revision + 1);
    assert_eq!(remaining[0].layout.blocks, [anchor.block]);
    host.edit(&exact);
    host.edit(&close(created.id, vec![logs, build]));
    for conflict in [
        close(created.id, vec![anchor]),
        close(window_id(), vec![build, logs]),
        close_tabs(before.version, id, None, vec![created.id]),
    ] {
        assert!(failure(&host, &conflict).contains("already in use"));
    }
    assert_eq!(host.version(), closed.version);

    let restore = undo(CloseTarget::Blocks(id), None);
    drop(fixture::send(&host.socket, &restore));
    let (restored, reopened) = catalog();
    assert_eq!(restored.version.revision, closed.version.revision + 1);
    assert_eq!(reopened, windows);
    assert_eq!(
        receipt(&host, &restore),
        RestoreReceipt {
            version: restored.version,
            windows,
        }
    );
    host.edit(&exact);
    assert_eq!(host.version(), restored.version);
}

#[test]
fn rejected_close_and_undo_saves_leave_no_replay_result() {
    let host = Host::persistent();
    let tab = tab(&host);
    let initial = host.version();
    let id = close_id();
    let close = close_tabs(initial, id, None, vec![tab.id]);
    let undo = undo(CloseTarget::Selection(id), None);
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let reject = "CREATE TRIGGER fail_replay_save BEFORE UPDATE ON workspaces
                  BEGIN SELECT RAISE(ABORT, 'close replay storage failure'); END;";
    let permit = "DROP TRIGGER fail_replay_save";

    db.execute_batch(reject).unwrap();
    assert!(failure(&host, &close).contains("close replay storage failure"));
    host.reject(&undo);
    assert_eq!(host.version(), initial);
    db.execute_batch(permit).unwrap();
    host.edit(&close);
    let closed = host.version();
    assert_eq!(closed.revision, initial.revision + 1);

    db.execute_batch(reject).unwrap();
    assert!(failure(&host, &undo).contains("close replay storage failure"));
    host.edit(&close);
    assert_eq!(host.version(), closed);
    db.execute_batch(permit).unwrap();
    let restored = receipt(&host, &undo);
    assert_eq!(restored.version.revision, closed.revision + 1);

    db.execute_batch(reject).unwrap();
    assert_eq!(receipt(&host, &undo), restored);
    host.edit(&close);
    assert_eq!(host.version(), restored.version);
}

#[test]
fn evicted_close_ids_cannot_close_restored_tabs() {
    let host = Host::new();
    let old = tab(&host);
    let other = tab(&host);
    let id = close_id();
    let close = close_tabs(host.version(), id, None, vec![old.id]);
    host.edit(&close);
    receipt(&host, &undo(CloseTarget::Selection(id), None));
    let mut latest = None;
    for _ in 0..128 {
        let id = close_id();
        let close = close_tabs(host.version(), id, None, vec![other.id]);
        host.edit(&close);
        receipt(&host, &undo(CloseTarget::Selection(id), None));
        latest = Some(close);
    }
    let before = host.version();
    host.edit(&latest.unwrap());
    assert!(failure(&host, &close).contains("catalog version is out of date"));
    let reused = close_tabs(before, id, None, vec![other.id]);
    assert!(failure(&host, &reused).contains("already in use"));
    assert_eq!(host.version(), before);
    assert!(fixture::catalog_tab(&host.socket, old.id).is_some());
}

#[test]
fn an_old_close_cannot_close_a_tab_after_host_restart() {
    let host = Host::persistent();
    let tab = tab(&host);
    let id = close_id();
    let close = close_tabs(host.version(), id, None, vec![tab.id]);
    host.edit(&close);
    receipt(&host, &undo(CloseTarget::Selection(id), None));
    let host = host.restart();
    let before = host.version();
    assert!(fixture::catalog_tab(&host.socket, tab.id).is_some());
    assert!(failure(&host, &close).contains("catalog version is out of date"));
    host.reject(&undo(CloseTarget::Selection(id), None));
    assert_eq!(host.version(), before);
}

#[test]
fn lost_session_close_and_undo_replies_replay_on_the_original_host_run() {
    let host = Host::persistent();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let window: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let selection = session_close(&host, work.id);
    let client = Some(ClientId(window_id().0));
    let other = Some(ClientId(window_id().0));
    let close = close_session(selection, client);
    let restore = undo(CloseTarget::Session(selection), client);
    let mut catalog = fixture::observe(&host.socket);
    let (before, windows) = catalog();

    drop(fixture::send(&host.socket, &close));
    let (closed, remaining) = catalog();
    assert_eq!(closed.version.revision, before.version.revision + 1);
    assert!(closed.sessions.is_empty() && remaining.is_empty());
    host.edit(&close);

    let holds = |client| fixture::closed_sessions(&host, client);
    assert_eq!(
        holds(client),
        [ClosedSession {
            session: work.clone().into_session(),
            selection
        }]
    );
    assert_eq!(holds(other), []);
    host.reject(&undo(CloseTarget::Session(selection), other));
    assert_eq!(host.version(), closed.version);

    drop(fixture::send(&host.socket, &restore));
    let (restored, reopened) = catalog();
    assert_eq!(restored.version.revision, closed.version.revision + 1);
    assert_eq!(restored.sessions, [work.into_session()]);
    assert_eq!(reopened, windows);
    assert_eq!(
        receipt(&host, &restore),
        RestoreReceipt {
            version: restored.version,
            windows,
        }
    );
    assert_eq!(holds(client), []);
    host.edit(&close);
    assert_eq!(host.version(), restored.version);

    let host = host.restart();
    let restarted = host.version();
    assert_ne!(restarted.epoch, restored.version.epoch);
    assert!(failure(&host, &close).contains("catalog version is out of date"));
    host.reject(&restore);
    assert_eq!(host.version(), restarted);
    assert!(fixture::catalog_tab(&host.socket, window.id).is_some());
}

#[test]
fn session_close_checks_its_own_members_after_an_unrelated_edit() {
    let host = Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let session = work.id;
    let empty = close_session(session_close(&host, session), None);
    let other: SessionCreateReceipt = host.json(&["session", "new", "Other"]);
    host.edit(&empty);
    host.run(&["undo"]);
    let before_window = close_session(session_close(&host, session), None);
    let work_tab: WindowView = host.json(&["window", "new", "--session", "Work"]);
    host.reject(&before_window);
    let before_service = close_session(session_close(&host, session), None);
    host.run(&["block", "new", "--kind", "listen-tunnel", "Work"]);
    host.reject(&before_service);
    let anchor = host.process(&host.name(work_tab.layout.blocks[0]));
    let before_split = close_session(session_close(&host, session), None);
    let split = host.tab(&fixture::split(
        work_tab.id,
        "second",
        anchor,
        SplitAxis::Horizontal,
    ));
    host.reject(&before_split);

    let selected = close_session(session_close(&host, session), None);
    host.run(&["session", "rename", "Work", "Project"]);
    host.run(&["window", "rename", &work_tab.id.to_string(), "Editor"]);
    host.run(&["block", "focus", &anchor.block.to_string(), "--zoom"]);
    host.run(&[
        "window",
        "resize-divider",
        &work_tab.id.to_string(),
        &anchor.block.to_string(),
        &split.layout.blocks[1].to_string(),
        "35",
    ]);
    let other_tab: WindowView = host.json(&["window", "new", "--session", "Other"]);
    host.edit(&selected);
    let closed = host.version();
    host.edit(&selected);
    assert_eq!(host.version(), closed);
    assert!(fixture::catalog_tab(&host.socket, work_tab.id).is_none());
    assert_eq!(
        fixture::catalog_tab(&host.socket, other_tab.id)
            .unwrap()
            .session,
        Some(other.id)
    );
}

#[test]
fn close_by_id_accepts_new_members_and_replays_only_the_same_guard() {
    let host = Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let selection = session_close(&host, work.id);
    let pending = close_session_by_id(selection);
    let late: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let reviewed = close_session(selection, None);
    let newer = host.version();
    assert!(failure(&host, &reviewed).contains("catalog version is out of date"));
    assert_eq!(host.version(), newer);

    host.edit(&pending);
    let closed = host.version();
    assert_eq!(closed.revision, newer.revision + 1);
    assert!(fixture::catalog_tab(&host.socket, late.id).is_none());
    let restored = receipt(&host, &undo(CloseTarget::Session(selection), None));
    assert_eq!(restored.windows, [late]);
    host.edit(&pending);
    assert!(failure(&host, &reviewed).contains("already in use"));
    let competing = SessionClose {
        close: close_id(),
        ..selection
    };
    assert!(
        failure(&host, &close_session_by_id(competing)).contains("catalog version is out of date")
    );
    assert_eq!(host.version(), restored.version);
}

#[test]
fn overlapping_session_closes_cannot_claim_or_restore_a_different_hold() {
    let host = Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let other: SessionCreateReceipt = host.json(&["session", "new", "Other"]);
    let first = session_close(&host, work.id);
    let client = Some(ClientId(window_id().0));
    let compete = SessionClose {
        close: close_id(),
        ..first
    };
    let original = close_session(first, client);
    let old_undo = undo(CloseTarget::Session(first), client);
    host.edit(&original);
    let closed = host.version();

    for conflict in [
        close_session(first, None),
        close_session(
            SessionClose {
                id: other.id,
                ..first
            },
            client,
        ),
        close_session(
            SessionClose {
                at: closed,
                ..first
            },
            client,
        ),
        close_tabs(closed, first.close, client, vec![window_id()]),
    ] {
        assert!(failure(&host, &conflict).contains("already in use"));
    }
    host.reject(&close_session(compete, None));
    host.reject(&close_session(session_close(&host, work.id), None));
    host.reject(&undo(CloseTarget::Session(compete), None));
    assert_eq!(host.version(), closed);

    let restored = receipt(&host, &old_undo);
    assert_eq!(restored.windows, []);
    assert_eq!(receipt(&host, &old_undo), restored);
    assert!(
        failure(&host, &close_session(compete, None)).contains("catalog version is out of date")
    );
    assert_eq!(host.version(), restored.version);

    let later = session_close(&host, work.id);
    host.edit(&close_session(later, client));
    let closed_again = host.version();
    host.reject(&old_undo);
    host.edit(&original);
    assert_eq!(host.version(), closed_again);
    assert_eq!(
        fixture::observe(&host.socket)().0.sessions,
        [other.into_session()]
    );
    let later_undo = undo(CloseTarget::Session(later), client);
    let receipt = receipt(&host, &later_undo);
    assert_eq!(receipt.windows, []);
    host.reject(&old_undo);
    assert_eq!(host.version(), receipt.version);
}

#[test]
fn failed_session_close_and_undo_saves_leave_no_replay_result() {
    let host = Host::persistent();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let selection = session_close(&host, work.id);
    let close = close_session(selection, None);
    let restore = undo(CloseTarget::Session(selection), None);
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let reject = "CREATE TRIGGER fail_session_save BEFORE UPDATE ON workspaces
                  BEGIN SELECT RAISE(ABORT, 'session close storage failure'); END;";
    let permit = "DROP TRIGGER fail_session_save";

    db.execute_batch(reject).unwrap();
    assert!(failure(&host, &close).contains("session close storage failure"));
    host.reject(&restore);
    assert_eq!(host.version(), selection.at);
    db.execute_batch(permit).unwrap();
    host.edit(&close);

    let closed = host.version();
    assert_eq!(closed.revision, selection.at.revision + 1);
    db.execute_batch(reject).unwrap();
    assert!(failure(&host, &restore).contains("session close storage failure"));
    host.edit(&close);
    assert_eq!(host.version(), closed);
    db.execute_batch(permit).unwrap();
    let restored = receipt(&host, &restore);
    assert_eq!(restored.version.revision, closed.revision + 1);
    assert_eq!(restored.windows, []);

    db.execute_batch(reject).unwrap();
    assert_eq!(receipt(&host, &restore), restored);
    host.edit(&close);
    assert_eq!(host.version(), restored.version);
}

#[test]
fn evicted_session_close_cannot_reapply_or_restore_a_reused_id() {
    let host = Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let other: SessionCreateReceipt = host.json(&["session", "new", "Other"]);
    let first = session_close(&host, work.id);
    let old_close = close_session(first, None);
    let old_undo = undo(CloseTarget::Session(first), None);
    host.edit(&old_close);
    let old_resolved = fixture::resolve_undo(&host, None, UndoSelector::Latest).unwrap();
    receipt(&host, &old_undo);

    let later = session_close(&host, work.id);
    host.edit(&close_session(later, None));
    receipt(&host, &undo(CloseTarget::Session(later), None));
    for _ in 0..128 {
        let selection = session_close(&host, other.id);
        host.edit(&close_session(selection, None));
        receipt(&host, &undo(CloseTarget::Session(selection), None));
    }
    let before = host.version();
    assert!(failure(&host, &old_close).contains("catalog version is out of date"));
    host.reject(&old_undo);
    assert_eq!(host.version(), before);

    let reused = SessionClose {
        at: before,
        ..first
    };
    host.edit(&close_session(reused, None));
    host.reject(&old_undo);
    host.reject(&old_resolved);
    let closed = host.version();
    assert_eq!(closed.revision, before.revision + 1);
    assert_eq!(
        fixture::observe(&host.socket)().0.sessions,
        [other.into_session()]
    );
    assert_eq!(
        receipt(&host, &undo(CloseTarget::Session(reused), None))
            .version
            .revision,
        closed.revision + 1
    );
}
