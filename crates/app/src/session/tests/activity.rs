//! Activity can lose its stream while tabs and terminals stay connected.

use super::Peer;
use crate::session;
use anyhow::Result;
use kade_client::host::Event;
use kade_client::{Connection, Endpoint};
use kade_protocol::api::activity::ActivityUpdate;
use kade_protocol::api::framing::{ACTIVITY_CATALOG, CATALOG_SUBSCRIBE};
use kade_protocol::{ErrorCode, frame};
use std::os::unix::net::UnixStream;
use std::thread;

fn watch(endpoint: Endpoint, target: Connection) -> Result<Peer<Event>> {
    Peer::start(|host, events| {
        thread::spawn(move || {
            host.watch_activity(
                &endpoint,
                &target,
                || events.is_closed(),
                |event| events.send_blocking(event).is_ok(),
            );
        });
    })
}

fn subscription(peer: &Peer<Event>) -> Result<UnixStream> {
    let mut stream = super::accept(&peer.listener)?;
    assert_eq!(
        frame::read_frame(&mut stream)?,
        (CATALOG_SUBSCRIBE, ACTIVITY_CATALOG.to_vec())
    );
    Ok(stream)
}

#[test]
fn workspace_activity_recovers_without_a_new_catalog() -> Result<()> {
    let endpoint = Endpoint::default();
    let lease = endpoint.connect();
    let target = lease.connection();
    let peer = watch(endpoint, target.clone())?;

    let mut stream = subscription(&peer)?;
    frame::write_frame(&mut stream, b'x', &[])?;
    assert!(
        matches!(peer.event()?, Event::Activity(t, Ok(ActivityUpdate::Report(rows)))
        if t == target && rows.is_empty())
    );

    let row = serde_json::to_vec(&serde_json::json!({
        "pane": "shell",
        "address": session::scene_process("shell"),
        "title": "Test",
        "activity": "working",
        "summary": "Building"
    }))?;
    frame::write_frame(&mut stream, b'a', &row)?;
    drop(stream);
    assert!(matches!(peer.event()?, Event::Activity(t, Err(_))
        if t == target));

    let mut stream = subscription(&peer)?;
    frame::write_frame(&mut stream, b'a', &row)?;
    frame::write_frame(&mut stream, b'x', &[])?;

    let Event::Activity(t, result) = peer.event()? else {
        panic!("Expected a fresh activity snapshot");
    };

    assert_eq!(t, target);
    let ActivityUpdate::Report(rows) = result? else {
        panic!("Expected an activity report");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].summary, "Building");

    drop(lease);
    drop(stream);
    assert!(peer.event().is_err() && peer.events.is_closed());
    peer.assert_idle();

    Ok(())
}

#[test]
fn a_rejected_activity_subscription_does_not_retry() -> Result<()> {
    let endpoint = Endpoint::default();
    let lease = endpoint.connect();
    let peer = watch(endpoint, lease.connection())?;
    let mut stream = subscription(&peer)?;
    ErrorCode::UnknownOperation.write(&mut stream, "")?;
    drop(stream);
    assert!(matches!(peer.event()?, Event::Activity(_, Err(_))));
    assert!(peer.event().is_err() && peer.events.is_closed());
    peer.assert_idle();
    Ok(())
}
