//! Exercise both sides of the managed launch over a real workspace socket.

use crate::control;
use crate::fixture::{self, Host};
use anyhow::{Context as _, Result};
use kade_client::api;
use kade_protocol::api::block::{PaneSplit, PaneTarget};
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::framing::launch::{Receipt, Request};
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::{FloatingBounds, SplitDirection};
use kade_protocol::terminal::{
    AttachMode, Claim, ControlState, Geometry, PaneControlStatus, USER_INPUT,
};
use kade_protocol::{BootId, RequestId, WindowId, frame};
use std::fs;
use std::io::Write as _;
use std::net::Shutdown;
use std::num::NonZeroU128;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const TAB: WindowId =
    WindowId(NonZeroU128::new(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef).unwrap());
const GRID: Geometry = Geometry::checked(129, 43).unwrap();

fn connect(socket: &Path) -> Result<UnixStream> {
    let stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    Ok(stream)
}

fn open(socket: &Path, request: &Request) -> Result<(UnixStream, Receipt)> {
    let mut stream = connect(socket)?;
    stream.write_all(&request.encode()?)?;
    let receipt = request.receive(&mut stream)?;
    Ok((stream, receipt))
}

fn reject(socket: &Path, request: &Request) -> Result<()> {
    let mut stream = connect(socket)?;
    stream.write_all(&request.encode()?)?;
    let error = request.receive(&mut stream).map(drop).unwrap_err();
    assert!(
        matches!(error, WorkspaceError::LaunchRejected(_)),
        "{error}"
    );
    Ok(())
}

fn new_tab(epoch: BootId, origin: u8) -> Request {
    Request::new(
        epoch,
        RequestId::new([origin; 16]).unwrap(),
        PaneTarget::NewWindow {
            id: TAB,
            session: None,
            inherit_from: None,
        },
        None,
        GRID,
    )
}

#[test]
fn a_shared_stream_starts_at_the_measured_size_and_preserves_the_working_directory() -> Result<()> {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let shell = root.join("report-shell");
    fixture::write_executable(
        &shell,
        r#"#!/bin/sh
set -e
{ printf '%s\n' "$PWD" "$KADE_TERMINAL"; stty size; } > "$HOME/start-$KADE_TERMINAL"
exec /bin/sh
"#,
    );
    let socket = root.join("tty.sock");
    let _host = fixture::spawn_host_at(root, &socket, &shell, false);
    let cwd = root.join("working directory");
    fs::create_dir(&cwd)?;
    let cwd = cwd.to_str().context("test directory must be Unicode")?;
    let session: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let (catalog, _) = fixture::observe(&socket)();
    let request = Request::new(
        catalog.version.epoch,
        RequestId::new([1; 16]).unwrap(),
        PaneTarget::NewWindow {
            id: TAB,
            session: Some(session.id),
            inherit_from: None,
        },
        Some(cwd.into()),
        GRID,
    );

    let (mut stream, created) = open(&socket, &request)?;
    let anchor = format!("shell-{TAB}");
    assert_eq!(created.placement.destination.session, Some(session.id));
    assert_eq!(
        created.placement.destination.layout.blocks,
        [created.placement.terminal.process.block]
    );
    assert_eq!(
        created.placement.version.revision,
        catalog.version.revision + 1
    );

    let report = |name: &str| {
        let path = root.join(format!("start-{name}"));
        let actual = fixture::wait_for("first PTY dimensions", || {
            let text = fs::read_to_string(&path).ok()?;
            (text.lines().count() == 3).then_some(text)
        });
        assert_eq!(actual, format!("{cwd}\n{name}\n43 129\n"));
    };
    report(&anchor);
    frame::write_frame(&mut stream, USER_INPUT, b"printf ok > attached\r")?;
    let marker = root.join("working directory/attached");
    fixture::wait_for("input on the launch stream", || {
        (fs::read(&marker).ok()? == b"ok").then_some(())
    });

    let split = Request::new(
        catalog.version.epoch,
        RequestId::new([2; 16]).unwrap(),
        PaneTarget::Split(PaneSplit {
            id: TAB,
            pane: "notes".into(),
            anchor: created.placement.terminal.process.into(),
            direction: SplitDirection::Down,
            percent: None,
            bounds: Some(FloatingBounds {
                x: 30,
                y: 60,
                width: 450,
                height: 250,
            }),
        }),
        None,
        GRID,
    );
    let (_stream, updated) = open(&socket, &split)?;
    report("notes");
    assert_eq!(updated.placement.destination.layout.floating.len(), 1);
    assert_eq!(
        updated.placement.version.revision,
        created.placement.version.revision + 1
    );
    let (after, _) = fixture::observe(&socket)();
    assert_eq!(updated.placement.version.revision, after.version.revision);
    assert!(
        after.focus.is_none(),
        "a local focus change cannot focus other clients"
    );
    let notes = after
        .terminals
        .iter()
        .find(|pane| pane.name == "notes")
        .context("missing notes pane")?;
    assert_eq!(notes.label, None);
    Ok(())
}

#[test]
fn resolving_a_lost_confirmation_keeps_the_original_child_and_owner() -> Result<()> {
    let host = Host::new();
    let (before, _) = fixture::observe(&host.socket)();
    let request = new_tab(before.version.epoch, 3);
    let lookup = request.resolve();
    reject(&host.socket, &lookup)?;

    let mut lost = connect(&host.socket)?;
    lost.write_all(&request.encode()?)?;
    let tab = fixture::wait_for("the host committed the launch", || {
        fixture::catalog_tab(&host.socket, TAB)
    });
    drop(lost);
    let pane = &host.name(tab.layout.blocks[0]);
    let mut owner = host.attach(AttachMode::Active, pane);
    control::set_claim(&mut owner, Claim::Take, 9, ControlState::Controlling);
    let status = || -> PaneControlStatus { host.json(&["block", "control", pane, "status"]) };
    let original = status();

    let mut recovered = connect(&host.socket)?;
    api::probe(&mut &recovered, &mut &recovered)?;
    recovered.write_all(&lookup.encode()?)?;
    let receipt = lookup.receive(&mut recovered)?;
    assert_eq!(receipt.placement.destination, tab);
    assert_eq!(
        receipt.placement.version.revision,
        before.version.revision + 1
    );
    assert_eq!(status(), original);

    frame::write_frame(&mut recovered, USER_INPUT, b"printf wrong > rejected\r")?;
    control::set_claim(&mut recovered, Claim::Request, 10, ControlState::Waiting);
    assert_eq!(status().controller, original.controller);
    frame::write_frame(&mut owner, USER_INPUT, b"printf ok > accepted\r")?;
    fixture::wait_for("the owner's input reached the shell", || {
        (fs::read(host.path("accepted")).ok()? == b"ok").then_some(())
    });
    assert!(
        !host.path("rejected").exists(),
        "the passive viewer took control"
    );

    let (_other, again) = open(&host.socket, &lookup)?;
    assert_eq!(receipt.position.0.stream(), again.position.0.stream());
    reject(&host.socket, &request)?;
    reject(&host.socket, &new_tab(before.version.epoch, 4).resolve())?;
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        receipt.placement.version.revision
    );
    Ok(())
}

#[test]
fn a_replacement_with_the_same_name_cannot_receive_an_old_attachment() -> Result<()> {
    let host = Host::new();
    let epoch = fixture::observe(&host.socket)().0.version.epoch;
    let request = new_tab(epoch, 5);
    let (mut first, receipt) = open(&host.socket, &request)?;
    frame::write_frame(&mut first, USER_INPUT, b"exit\r")?;
    fixture::wait_for("first terminal exited", || {
        fixture::catalog_tab(&host.socket, TAB)
            .is_none()
            .then_some(())
    });

    let (_replacement, next) = open(&host.socket, &new_tab(epoch, 6))?;
    assert_eq!(
        receipt.placement.terminal.name,
        next.placement.terminal.name
    );
    assert_ne!(
        receipt.placement.destination.layout.blocks,
        next.placement.destination.layout.blocks
    );
    assert_ne!(receipt.position.0.stream(), next.position.0.stream());
    reject(&host.socket, &request.resolve())?;
    Ok(())
}

#[test]
fn restart_rejects_both_an_old_launch_and_a_lookup_of_a_restored_terminal() -> Result<()> {
    let host = Host::persistent();
    let epoch = fixture::observe(&host.socket)().0.version.epoch;
    let request = new_tab(epoch, 7);
    drop(open(&host.socket, &request)?);
    let host = host.restart();
    let (before, tabs) = fixture::observe(&host.socket)();
    assert_ne!(before.version.epoch, epoch);
    assert!(tabs.iter().any(|entry| entry.id == TAB));

    reject(&host.socket, &request)?;
    reject(&host.socket, &request.resolve())?;
    reject(&host.socket, &new_tab(before.version.epoch, 7).resolve())?;
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        before.version.revision
    );
    Ok(())
}

#[test]
fn incomplete_and_invalid_requests_leave_the_workspace_unchanged() -> Result<()> {
    let host = Host::new();
    let (before, tabs) = fixture::observe(&host.socket)();
    let request = new_tab(before.version.epoch, 8);
    let mut stream = connect(&host.socket)?;
    let bytes = request.encode()?;
    stream.write_all(&bytes[..bytes.len() - 1])?;
    stream.shutdown(Shutdown::Write)?;
    let (op, _) = frame::read_frame(&mut stream)?;
    assert_eq!(op, b'e');

    let absent = host.path("missing directory");
    let invalid = Request::new(
        before.version.epoch,
        RequestId::new([9; 16]).unwrap(),
        PaneTarget::NewWindow {
            id: TAB,
            session: None,
            inherit_from: None,
        },
        Some(absent.to_string_lossy().into_owned()),
        GRID,
    );
    reject(&host.socket, &invalid)?;
    reject(&host.socket, &request.resolve())?;
    let (after, current) = fixture::observe(&host.socket)();
    assert_eq!(before.version.revision, after.version.revision);
    assert_eq!(before.terminals, after.terminals);
    assert_eq!(tabs, current);
    Ok(())
}
