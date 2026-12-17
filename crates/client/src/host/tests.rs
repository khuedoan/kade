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

#[test]
fn activity_and_catalog_can_arrive_in_either_order_when_a_name_is_reused() {
    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let now = Instant::now();
    let first = workspace(1).catalog.process("main").unwrap();
    let mut next = workspace(2);
    next.catalog.terminals[0].process_id = serde_json::from_value(json!("6".repeat(32))).unwrap();
    let second = next.catalog.process("main").unwrap();
    let report = |address| {
        let row = serde_json::from_value(json!({
            "address": address, "pane": "main", "title": "Build",
            "activity": "working", "summary": "Working"
        }))
        .unwrap();
        Event::Activity(connection.clone(), Ok(ActivityUpdate::Report(vec![row])))
    };
    let show = |host: &ServerEngine| {
        let activity = &host.current().unwrap().activity;
        let shown = activity.get("main").map(|row| row.address);
        assert_eq!(
            shown,
            activity.reports().next().map(|entry| entry.row.address)
        );
        shown
    };

    host.receive(report(first), now).unwrap();
    assert_eq!(show(&host), Some(first));
    let previous = host.current().unwrap().clone();

    host.receive(report(second), now).unwrap();
    assert_eq!(show(&host), None);
    host.receive(Event::Update(connection.clone(), next), now)
        .unwrap();
    assert_eq!(show(&host), Some(second));
    assert_eq!(previous.activity.get("main").unwrap().address, first);
    assert_eq!(
        host.current()
            .unwrap()
            .activity
            .reports()
            .next()
            .unwrap()
            .changed,
        Some(now)
    );

    let mut restarted = workspace(3);
    restarted.catalog.version.epoch = "7".repeat(32).parse().unwrap();
    let third = restarted.catalog.process("main").unwrap();
    host.receive(Event::Update(connection.clone(), restarted), now)
        .unwrap();
    assert_eq!(show(&host), None);
    host.receive(report(first), now).unwrap();
    assert_eq!(show(&host), None);
    host.receive(report(third), now).unwrap();
    assert_eq!(show(&host), Some(third));
}

#[test]
fn lean_snapshot_order() {
    use crate::workspace::Workspace;
    let now = Instant::now();
    for line in include_str!("../../tests/fixtures/snapshot-order.tsv").lines() {
        let [live, current, epoch, next, accepted] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let live = live.parse::<bool>().unwrap();
        let expected = accepted.parse::<bool>().unwrap();
        let previous = workspace(current.parse().unwrap());
        let mut incoming = workspace(next.parse().unwrap());
        incoming.catalog.version.epoch = epoch.repeat(32).parse().unwrap();

        let losses: &[bool] = if live { &[false] } else { &[false, true] };
        for &explicit_loss in losses {
            let mut host = ServerEngine::default();
            let mut view = Workspace::default();
            let endpoint = host.endpoint();
            let lease = endpoint.connect();
            let source = lease.connection();
            assert!(host.receive(Event::Opening(lease), now).is_none());
            host.receive(Event::Bootstrap(source.clone(), previous.clone()), now)
                .unwrap();
            view.update(&host.current().unwrap().workspace).unwrap();
            let new = Arc::new(incoming.clone().into());
            let (attempt, event) = if live {
                (source.clone(), Event::Update(source, incoming.clone()))
            } else {
                view.disconnect();
                if explicit_loss {
                    host.receive(Event::Lost(source.clone()), now).unwrap();
                }
                let lease = endpoint.connect();
                let retry = lease.connection();
                let lost = host.receive(Event::Opening(lease), now);
                assert_eq!(lost.is_some(), !explicit_loss);
                assert!(host.receive(Event::Lost(source), now).is_none());
                (retry.clone(), Event::Bootstrap(retry, incoming.clone()))
            };
            let result = host.receive(event, now);
            assert_eq!(result.is_some(), expected, "host feed: {line}");
            assert_eq!(view.update(&new).is_some(), expected, "structure: {line}");
            assert_eq!(endpoint.accepts(&attempt), live || expected, "{line}");
            assert_eq!(host.current().is_some(), live || expected, "{line}");
            assert_eq!(view.live().is_some(), live || expected, "{line}");
            let visible = if expected { &incoming } else { &previous };
            assert_eq!(
                view.workspace().unwrap().catalog.version,
                visible.catalog.version,
                "{line}"
            );
            if !live && !expected {
                let lease = endpoint.connect();
                let retry = lease.connection();
                assert!(host.receive(Event::Opening(lease), now).is_none());
                host.receive(Event::Bootstrap(retry, previous.clone()), now)
                    .expect("current retry");
            }
        }
    }
}

#[test]
fn a_rejected_bootstrap_retires_its_stream_before_the_next_update() {
    use crate::api::Subscription;
    use crate::host::recovery::{Recovery, RetryDelay};
    use std::io::Cursor;

    let mut host = ServerEngine::default();
    let first = connect(&mut host);
    let now = Instant::now();
    host.receive(Event::Update(first, workspace(5)), now)
        .unwrap();

    let mut wire = Vec::new();
    let old = workspace(1);
    old.write_after(&mut wire, None).unwrap();
    workspace(2).write_after(&mut wire, Some(&old)).unwrap();
    let mut rejected = false;
    Recovery::new("rollback").catalog(
        &host.endpoint(),
        &RetryDelay::default(),
        || true,
        || {
            Ok(Subscription::open(
                ProtocolPolicy::Exact,
                || false,
                |_| Ok(crate::Stream::new(Cursor::new(wire.clone()), Vec::new())),
            )
            .expect("open test stream"))
        },
        |event, _| {
            match event {
                Event::Opening(_) => assert!(matches!(
                    host.receive(event, now),
                    Some(Change::Disconnected)
                )),
                Event::Bootstrap(_, _) => rejected = host.receive(event, now).is_none(),
                Event::Lost(_) => return false,
                Event::Update(_, _) | Event::Activity(_, _) => panic!("read from a retired stream"),
            }
            true
        },
    );
    assert!(rejected);
    assert!(host.current().is_none());
}
