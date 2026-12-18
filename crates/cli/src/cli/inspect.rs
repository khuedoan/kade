//! Report identifiers from one confirmed workspace revision.

use super::targets::{Targets, resolve_session, resolve_window, resource};
use super::{Destination, print_api};
use anyhow::{Context as _, Result, bail};
use kade_client::api::target;
use kade_protocol::api::block::TerminalResource;
use kade_protocol::api::catalog::{CatalogVersion, WorkspaceSnapshot};
use kade_protocol::api::request::{ApiRequest, SessionRequest, WindowRequest};
use kade_protocol::api::server::HostBuild;
use kade_protocol::api::session::SessionInfo;
use kade_protocol::api::window::WindowView;
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use rustix::process::geteuid;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
pub(super) struct Identity<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    uid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    socket: Option<&'a Path>,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<&'a str>,
    host: Option<&'a str>,
    build: &'a HostBuild,
    protocol: u16,
    #[serde(flatten)]
    version: CatalogVersion,
    session: Option<SessionId>,
    window: Option<WindowId>,
    block: Option<BlockId>,
    process: Option<ProcessRef>,
}

fn current<'a>(
    destination: &Destination,
    snapshot: &'a WorkspaceSnapshot,
) -> Result<Option<&'a TerminalResource>> {
    destination
        .current_block()?
        .map(|id| resource(&snapshot.catalog, id))
        .transpose()
}

pub(super) fn identity<'a>(
    destination: &'a Destination,
    snapshot: &'a WorkspaceSnapshot,
) -> Result<Identity<'a>> {
    let catalog = &snapshot.catalog;
    let block = current(destination, snapshot)?;
    let window = block.and_then(|b| target::containing(&snapshot.windows, b.block_id));
    Ok(Identity {
        uid: destination.uses_local_context().then(|| geteuid().as_raw()),
        socket: destination.host().workspace_socket(),
        server: destination
            .host()
            .is_remote()
            .then(|| destination.host().identity()),
        host: catalog.host_name.as_deref(),
        build: &catalog.host_build,
        protocol: catalog.protocol,
        version: catalog.version,
        session: block.and_then(|b| b.session),
        window: window.map(|window| window.id),
        block: block.map(|b| b.block_id),
        process: block.map(|b| b.process(catalog.version.epoch)),
    })
}

pub(super) fn whoami(destination: &Destination, json: bool) -> Result<()> {
    let mut targets = Targets::new(destination);
    let me = identity(destination, targets.snapshot()?)?;
    if json {
        return print_api(&me);
    }
    if let Some(uid) = me.uid {
        println!("UID\t{uid}");
    }
    if let Some(socket) = me.socket {
        println!("Socket\t{}", socket.display());
    }
    if let Some(server) = me.server {
        println!("Address\t{server}");
    }
    println!("Host\t{}", me.host.or(me.server).unwrap_or("local"));
    println!("Server\t{} (protocol {})", me.build.version, me.protocol);
    println!("Epoch\t{}", me.version.epoch);
    if let Some(id) = me.session {
        println!("Session\t{id}");
    }
    if let Some(id) = me.window {
        println!("Window\t{id}");
    }
    if let Some(process) = me.process {
        println!("Block\t{}", process.block);
        println!("Process\t{}", process.process);
    }
    Ok(())
}

pub(super) fn session(
    destination: &Destination,
    reference: Option<&str>,
    json: bool,
) -> Result<()> {
    let id = Targets::new(destination).selected_session(reference)?;
    let session: SessionInfo = destination
        .query(&ApiRequest::Session(SessionRequest::Inspect { id }))?
        .one()?;
    if json {
        return print_api(&session);
    }
    println!("Session\t{} ({})", session.name, id);
    for window in session.windows {
        let selected = if Some(window) == session.active_window {
            " (active)"
        } else {
            ""
        };
        println!("Window\t{window}{selected}");
    }
    for block in session.blocks {
        println!("Block\t{block}");
    }
    Ok(())
}

fn select_window(
    destination: &Destination,
    snapshot: &WorkspaceSnapshot,
    reference: Option<&str>,
    session: Option<&str>,
) -> Result<WindowId> {
    let scope = session
        .map(|s| resolve_session(&snapshot.catalog.sessions, s))
        .transpose()?;
    let windows = snapshot
        .windows
        .iter()
        .filter(|window| scope.is_none_or(|id| window.session == Some(id)));
    if let Some(reference) = reference {
        return Ok(resolve_window(windows, reference)?);
    }
    if scope.is_none()
        && let Some(block) = current(destination, snapshot)?
    {
        return target::containing(&snapshot.windows, block.block_id)
            .map(|window| window.id)
            .context("The block is detached");
    }
    let mut active = windows.filter(|window| window.focus.is_active);
    let first = active.next().context("No active window")?;
    if active.next().is_some() {
        bail!("Specify a window or session");
    }
    Ok(first.id)
}

pub(super) fn window(
    destination: &Destination,
    reference: Option<&str>,
    session: Option<&str>,
    json: bool,
) -> Result<()> {
    let mut targets = Targets::new(destination);
    let id = match (reference, session) {
        (Some(reference), None) => targets.window(reference)?,
        _ => select_window(destination, targets.snapshot()?, reference, session)?,
    };
    let window: WindowView = destination
        .query(&ApiRequest::Window(WindowRequest::Inspect { id }))?
        .one()?;
    if json {
        return print_api(&window);
    }

    println!("Window\t{} ({})", window.layout.name, window.id);
    if let Some(id) = window.session {
        println!("Session\t{id}");
    }
    for block in &window.layout.blocks {
        let state = if Some(*block) == window.focus.zoomed_block_id {
            " (zoomed)"
        } else if *block == window.focus.focused_block_id {
            " (focused)"
        } else {
            ""
        };
        println!("Block\t{block}{state}");
    }
    Ok(())
}
