use super::{ActivityFeed, Change, Event, ServerEngine};
use crate::Connection;
use kade_protocol::api::activity::ActivityUpdate;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL};
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;

fn workspace(revision: u64) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        catalog: serde_json::from_value(json!({
            "protocol": WORKSPACE_PROTOCOL,
            "epoch": "1".repeat(32),
            "revision": revision,
            "host_build": {"version": "test"},
            "split_policy": "auto_balance",
            "undo_seconds": 60,
            "terminals": [{"name":"main", "session":"3".repeat(32), "block_id":"2".repeat(32),"process_id":"5".repeat(32)}],
            "sessions": [{"id":"3".repeat(32),"name":"Build"}]
        }))
        .unwrap(),
        windows: vec![
            serde_json::from_value(json!({
                "id":"4".repeat(32), "session":"3".repeat(32),
                "is_active":true,"focused_block_id":"2".repeat(32),
                "layout":{"name":"Editor","blocks":["2".repeat(32)],"tree":{"k":"p","i":0}}
            }))
            .unwrap(),
        ],
    }
}

fn connect(host: &mut ServerEngine) -> Connection {
    let lease = host.endpoint().connect();
    let source = lease.connection();
    let now = Instant::now();
    assert!(host.receive(Event::Opening(lease), now).is_none());
    assert!(host.current().is_none());
    let event = Event::Bootstrap(source.clone(), workspace(1));
    assert!(matches!(host.receive(event, now), Some(Change::Connected(id)) if id == source));
    source
}

#[test]
fn a_launch_before_the_session_catalog_keeps_its_viewer_and_scope() {
    use crate::api::{session_id, window_id};
    use crate::session::{LiveSession, SessionScope, Viewport};
    use crate::terminal::viewer::channel;
    use kade_protocol::api::session::SessionView;

    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let first = Arc::clone(&host.current().unwrap().workspace);
    let id = session_id();
    let scope = SessionScope::Named(id);
    let window = window_id();
    let pane = crate::test_pane(1);
    let view = Viewport::default();
    let (input, _driver) = channel(pane);
    {
        let pending = LiveSession::for_pending_window(&first, scope).unwrap();
        assert_eq!(pending.scope(), scope);
        assert!(pending.snapshot().is_none());
        pending
            .attach_launch(&view, pane, window, input.viewer())
            .unwrap();
    }
    assert!(host.subscribe(Some(id)).is_none());

    let mut catalog = workspace(2);
    catalog.catalog.sessions.push(SessionView {
        id,
        name: "Review".into(),
    });
    let now = Instant::now();
    host.receive(Event::Update(connection.clone(), catalog), now)
        .unwrap();
    assert!(LiveSession::for_pending_window(&first, scope).is_none());
    let current = Arc::clone(&host.current().unwrap().workspace);
    let attached = {
        let (duplicate, _second) = channel(pane);
        let listed = LiveSession::listed(&current, scope).unwrap();
        assert_eq!(listed.snapshot().unwrap().session().unwrap().id, id);
        listed.attach_launch(&view, pane, window, duplicate.viewer())
    };
    assert!(attached.is_none());
    assert_eq!(input.viewer().active_pane(), Some(pane));

    host.receive(Event::Lost(connection), now).unwrap();
    let missing = SessionScope::Named(session_id());
    assert!(LiveSession::for_pending_window(&current, missing).is_none());
    drop(host);
    assert!(input.viewer().active_pane().is_none());
}

#[test]
fn windows_share_one_revision_and_late_subscribers_see_the_latest_report() {
    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let now = Instant::now();
    let first = host.current().unwrap().clone();
    let (owner, position) = first
        .workspace
        .owner(first.workspace.catalog.terminals[0].block_id)
        .unwrap();
    assert_eq!(owner.layout.name, "Editor");
    assert_eq!(position, 0);

    let event = Event::Activity(connection.clone(), Ok(ActivityUpdate::Report(Vec::new())));
    assert!(matches!(host.receive(event, now), Some(Change::Activity)));
    let second = host.current().unwrap().clone();
    assert!(Arc::ptr_eq(&first.workspace, &second.workspace));
    assert_eq!(second.activity.feed(), ActivityFeed::Live);
    assert_eq!(first.activity.feed(), ActivityFeed::Waiting);

    let event = Event::Update(connection.clone(), workspace(3));
    assert!(matches!(host.receive(event, now), Some(Change::Workspace)));
    for late in [
        Event::Bootstrap(connection.clone(), workspace(1)),
        Event::Update(connection, workspace(2)),
    ] {
        assert!(host.receive(late, now).is_none());
    }
    let latest = host.current().unwrap();
    assert_eq!(latest.workspace.catalog.version.revision, 3);
    assert!(Arc::ptr_eq(&latest.activity, &second.activity));
}

#[test]
fn lost_connections_and_foreign_hosts_cannot_publish_or_clear_the_current_view() {
    let mut host = ServerEngine::default();
    let mut other = ServerEngine::default();
    let first = connect(&mut host);
    let foreign = connect(&mut other);
    let now = Instant::now();
    let event = Event::Lost(first.clone());
    assert!(matches!(
        host.receive(event, now),
        Some(Change::Disconnected)
    ));
    assert!(host.current().is_none());
    let current = connect(&mut host);

    for stale in [first, foreign] {
        for event in [
            Event::Update(stale.clone(), workspace(10)),
            Event::Activity(stale.clone(), Ok(ActivityUpdate::Report(Vec::new()))),
            Event::Lost(stale),
        ] {
            assert!(host.receive(event, now).is_none());
        }
    }
    let live = host.current().unwrap();
    assert_eq!(live.workspace.catalog.version.revision, 1);
    assert_eq!(live.activity.feed(), ActivityFeed::Waiting);

    let error = Event::Activity(
        current.clone(),
        Err(crate::Error::Canceled("Activity stream")),
    );
    assert!(matches!(host.receive(error, now), Some(Change::Activity)));
    assert_eq!(
        host.current().unwrap().activity.feed(),
        ActivityFeed::Unavailable
    );
    let report = Event::Activity(current, Ok(ActivityUpdate::Report(Vec::new())));
    assert!(matches!(host.receive(report, now), Some(Change::Activity)));
    assert_eq!(host.current().unwrap().activity.feed(), ActivityFeed::Live);
}

#[test]
fn a_notification_is_bound_to_one_connection_and_process() {
    use kade_protocol::api::activity::HostNotice;
    use kade_protocol::terminal::{Address, TerminalNotice};
    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let now = Instant::now();
    let initial = host.current().unwrap().clone();
    let mut notice = HostNotice {
        pane: "main".into(),
        address: initial.workspace.catalog.process("main").unwrap(),
        notice: TerminalNotice::from_text("Build", "Ready").unwrap(),
    };
    let deliver = |host: &mut ServerEngine, message: &HostNotice| {
        host.receive(
            Event::Activity(
                connection.clone(),
                Ok(ActivityUpdate::Notice(message.clone())),
            ),
            now,
        )
    };
    assert!(matches!(
        deliver(&mut host, &notice),
        Some(Change::Notice(_))
    ));
    assert!(Arc::ptr_eq(
        &initial.activity,
        &host.current().unwrap().activity
    ));
    let process = notice.address;
    notice.address.process = Address::decode(&[3; 48]).unwrap().process;
    assert!(deliver(&mut host, &notice).is_none());
    notice.address = process;
    assert!(matches!(
        host.receive(Event::Lost(connection.clone()), now),
        Some(Change::Disconnected)
    ));
    let _new_connection = connect(&mut host);
    assert!(deliver(&mut host, &notice).is_none());
}
