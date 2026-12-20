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
