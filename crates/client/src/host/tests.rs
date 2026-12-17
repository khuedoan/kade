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

#[test]
fn titles_follow_the_selected_block_and_never_cross_process_generations() {
    use kade_protocol::api::activity::{MetadataSnapshot, MetadataVersion, TerminalMetadata};
    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let view = host.current().unwrap();
    let process = view
        .workspace
        .focused(&view.workspace.tabs()[0])
        .unwrap()
        .process;
    let row = TerminalMetadata {
        address: process,
        title: Some("nvim".into()),
        directory: Some("/src".into()),
        foreground: None,
        program: None,
        status: None,
        progress: None,
        ports: Vec::new(),
        exit_code: None,
    };
    let now = Instant::now();
    let metadata = |epoch, revision, terminals| {
        let version = MetadataVersion { epoch, revision };
        Event::Activity(
            connection.clone(),
            Ok(ActivityUpdate::Metadata(MetadataSnapshot {
                version,
                terminals,
            })),
        )
    };
    host.receive(metadata(process.boot, 2, vec![row]), now)
        .unwrap();
    let other = serde_json::from_value(json!("8".repeat(32))).unwrap();
    for (epoch, revision) in [(process.boot, 1), (process.boot, 2), (other, 3)] {
        assert!(
            host.receive(metadata(epoch, revision, Vec::new()), now)
                .is_none()
        );
    }
    let old = host.current().unwrap().clone();
    let mut next = workspace(2);
    next.catalog.terminals[0].process_id = serde_json::from_value(json!("6".repeat(32))).unwrap();
    host.receive(Event::Update(connection, next), now).unwrap();
    let view = host.current().unwrap();
    let replacement = view.workspace.focused(&view.workspace.tabs()[0]).unwrap();
    assert!(view.activity.metadata(replacement.process).is_none());
    assert_eq!(
        old.activity.metadata(process).unwrap().title.as_deref(),
        Some("nvim")
    );
}

#[test]
fn a_background_window_presents_its_focused_split_before_attachment() {
    let mut next = workspace(2);
    let mut second = next.catalog.terminals[0].clone();
    second.name = "compiler".to_owned();
    second.block_id = "6".repeat(32).parse().unwrap();
    second.process_id = "7".repeat(32).parse().unwrap();
    let window = &mut next.windows[0];
    window.layout.blocks.push(second.block_id);
    window.layout.tree = serde_json::from_value(json!({
        "k":"s", "d":"x", "r":0.5, "a":{"k":"p","i":0}, "b":{"k":"p","i":1}
    }))
    .unwrap();
    window.focus.focused_block_id = second.block_id;
    next.catalog.terminals.push(second);
    let view = super::HostSnapshot::from(next);
    let focused = view.focused(&view.tabs()[0]).unwrap();
    assert_eq!(focused.name, "compiler");
    assert_eq!(Some(focused.process), view.catalog.process("compiler"));
}

#[test]
fn a_session_updates_only_for_its_own_windows_and_resources() {
    use kade_protocol::api::block::{BlockMetadata, ServiceSpec, ServiceView};
    use kade_protocol::api::session::SessionView;
    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let now = Instant::now();
    let publish = |host: &mut ServerEngine, snapshot| {
        assert!(matches!(
            host.receive(Event::Update(connection.clone(), snapshot), now),
            Some(Change::Workspace)
        ));
    };
    let build = "3".repeat(32).parse().unwrap();
    let other = "5".repeat(32).parse().unwrap();
    let initial = host.session(Some(build)).unwrap();
    let shell = initial.blocks().ids()[0];
    let Some(BlockMetadata::Terminal {
        location: Some(position),
        ..
    }) = initial.blocks().get(shell).map(|b| &b.metadata)
    else {
        panic!("missing terminal location");
    };
    assert_eq!(Some(position.window), initial.active_window());
    assert!(position.focused);

    let mut added = workspace(2);
    added.catalog.sessions.push(SessionView {
        id: other,
        name: "Other".into(),
    });
    let service = ServiceView {
        block_id: "9".repeat(32).parse().unwrap(),
        session: Some(other),
        provider: ServiceSpec::Filesystem {
            root: "/tmp".into(),
        },
    };
    added.catalog.services.push(service.clone());
    publish(&mut host, added.clone());
    let background = host.session(Some(other)).unwrap();
    assert_eq!(background.blocks().ids(), &[service.block_id]);
    assert!(!background.is_empty());
    assert_eq!(background.windows(), &[]);
    assert!(Arc::ptr_eq(&initial, &host.session(Some(build)).unwrap()));

    added.catalog.version.revision = 3;
    added.catalog.terminals[0].label = Some("CI".into());
    publish(&mut host, added.clone());
    let renamed = host.session(Some(build)).unwrap();
    assert_eq!(renamed.version().revision, 3);
    assert_eq!(
        renamed
            .blocks()
            .changes(initial.blocks())
            .collect::<Vec<_>>(),
        [shell]
    );
    assert!(Arc::ptr_eq(
        &background,
        &host.session(Some(other)).unwrap()
    ));

    added.catalog.version.revision = 4;
    added.catalog.services.clear();
    publish(&mut host, added);
    let empty = host.session(Some(other)).unwrap();
    assert!(empty.is_empty());
    assert_eq!(
        empty
            .blocks()
            .changes(background.blocks())
            .collect::<Vec<_>>(),
        [service.block_id]
    );
    assert!(Arc::ptr_eq(&renamed, &host.session(Some(build)).unwrap()));
}

#[test]
fn session_subscribers_ignore_unrelated_publications_and_resume_after_disconnect() {
    use kade_protocol::api::session::SessionView;
    use std::future::Future as _;
    use std::task::{Context, Poll, Waker};
    let mut host = ServerEngine::default();
    let connection = connect(&mut host);
    let id = "3".repeat(32).parse().unwrap();
    let mut feed = host.subscribe(Some(id)).unwrap();
    let poll = |feed: &mut super::SessionFeed| {
        let next = std::pin::pin!(feed.changed());
        next.poll(&mut Context::from_waker(Waker::noop()))
    };
    let mut changed = workspace(2);
    changed.catalog.sessions.push(SessionView {
        id: "5".repeat(32).parse().unwrap(),
        name: "Background".into(),
    });
    let now = Instant::now();
    let _background = host.receive(Event::Update(connection.clone(), changed), now);
    assert_eq!(poll(&mut feed), Poll::Pending);
    let mut renamed = workspace(3);
    renamed.catalog.sessions[0].name = "Editor".into();
    let _renamed = host.receive(Event::Update(connection.clone(), renamed), now);
    assert_eq!(poll(&mut feed), Poll::Ready(true));
    assert_eq!(feed.current().unwrap().session().unwrap().name, "Editor");
    let _lost = host.receive(Event::Lost(connection), now);
    assert_eq!(poll(&mut feed), Poll::Ready(true));
    assert!(feed.current().is_none());

    let lease = host.endpoint().connect();
    let next = lease.connection();
    let _attempt = host.receive(Event::Opening(lease), now);
    let _connected = host.receive(Event::Bootstrap(next, workspace(4)), now);
    assert_eq!(poll(&mut feed), Poll::Ready(true));
    assert_eq!(feed.current().unwrap().session().unwrap().name, "Build");
}
