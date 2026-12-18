//! Serve the initial handshake, subscriptions and terminal attachments.

use crate::activity::ActivityReport;
use crate::admission::Admission;
use crate::blocks::terminal::{TerminalProcess, ViewStart};
use crate::{Error, Result, Server};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing;
use kade_protocol::api::framing::{
    ACTIVITY_CATALOG, CATALOG_SUBSCRIBE, COMMAND, PROBE, PUBLISHED_PEER, WORKSPACE_CATALOG,
};
use kade_protocol::frame;
use kade_protocol::terminal::{self, Address, AttachRequest, BOUND};
use kade_transport::local::{UnixStream as Stream, listener};
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const ACTIVITY_HEARTBEAT: Duration = Duration::from_secs(2);

pub(super) fn json(stream: &mut Stream, op: u8, value: impl Serialize) -> Result<()> {
    Ok(frame::write_message(
        stream,
        op,
        &serde_json::to_vec(&value)?,
    )?)
}

pub(super) fn rows(
    stream: &mut Stream,
    op: u8,
    items: impl IntoIterator<Item = impl Serialize>,
) -> Result<()> {
    for item in items {
        json(stream, op, item)?;
    }

    Ok(())
}

impl Server {
    fn subscribe(&self, stream: &mut Stream, access: &Admission) -> Result<()> {
        let mut previous: Option<WorkspaceSnapshot> = None;

        while !self.stopping.load(Ordering::Relaxed) {
            let revision = previous.as_ref().map(|last| last.catalog.version.revision);
            let Some(update) = self.catalog_update(revision, access) else {
                frame::write_frame(stream, b'h', &[])?;
                continue;
            };

            update.write_after(stream, previous.as_ref())?;
            previous = Some(update);
        }

        Ok(())
    }

    pub(super) fn handle_connection(self: &Arc<Self>, stream: &mut Stream) {
        if let Err(error) = self.handle(stream) {
            drop(error.code().write(stream, &error.to_string()));
        }
    }

    fn handle(self: &Arc<Self>, stream: &mut Stream) -> Result<()> {
        listener::accept(stream)?;
        listener::limit(stream.set_read_timeout(Some(Duration::from_secs(5))))?;
        listener::limit(stream.set_write_timeout(Some(Duration::from_secs(5))))?;

        let (mut op, mut data) = frame::read_frame(stream)?;
        let access = if op == PUBLISHED_PEER {
            let peer = serde_json::from_slice(&data)?;
            (op, data) = frame::read_frame(stream)?;
            Admission::Device(peer)
        } else {
            Admission::Local
        };
        if op == framing::CHECKED_COMMAND {
            let command = framing::accept_checked(stream, &data, self.epoch)?;
            listener::limit(stream.set_read_timeout(None))?;
            return self.command(&access, stream, command);
        }

        if op == PROBE {
            json(stream, PROBE, self.server_info())?;
            if data != WORKSPACE_PROTOCOL.to_be_bytes() {
                return Ok(());
            }

            (op, data) = frame::read_frame(stream)?;
        }

        if op == framing::launch::LAUNCH_ATTACH {
            listener::limit(stream.set_read_timeout(None))?;
            return self.launch_and_attach(access.caller(), stream, &data);
        }

        if op == COMMAND {
            let command = framing::read_command(stream, data)?;
            listener::limit(stream.set_read_timeout(None))?;
            return self.command(&access, stream, command);
        }

        listener::limit(stream.set_read_timeout(None))?;
        match (op, data.as_slice()) {
            (CATALOG_SUBSCRIBE, WORKSPACE_CATALOG) => self.subscribe(stream, &access),
            (CATALOG_SUBSCRIBE, ACTIVITY_CATALOG) => self.subscribe_activity(stream),

            (BOUND, data) => self.attach_terminal(stream, data),
            _ => Err(kade_protocol::ErrorCode::UnknownOperation.into()),
        }
    }

    fn attach_terminal(self: &Arc<Self>, stream: &mut Stream, data: &[u8]) -> Result<()> {
        let request = AttachRequest::decode(data)?;
        if !terminal::valid_name(request.name()) {
            return Err(Error::Invalid("terminal name"));
        }
        let pane = self.sessions.read().live_pane(request.name())?;

        let actual = pane.binding.process;
        request.address().check(actual)?;
        frame::write_frame(stream, BOUND, &Address::encode(actual))?;
        self.attach_shell(stream, &pane.shell, request.into())
    }

    pub(super) fn attach_shell(
        &self,
        stream: &mut Stream,
        shell: &TerminalProcess,
        start: ViewStart,
    ) -> Result<()> {
        let restore_on_shutdown =
            (self.sessions.persistent() && shell.is_interactive()).then_some(&self.stopping);
        Ok(shell.attach(stream, start, restore_on_shutdown)?)
    }

    fn subscribe_activity(&self, stream: &mut Stream) -> Result<()> {
        let mut seen = None;
        let mut previous: Option<Arc<ActivityReport>> = None;
        let mut sent = Instant::now();

        while !self.stopping.load(Ordering::Relaxed) {
            self.refresh_metadata(ACTIVITY_HEARTBEAT);
            let (revision, notices) = self
                .activity_change
                .wait(seen, ACTIVITY_HEARTBEAT.saturating_sub(sent.elapsed()));

            if seen != Some(revision) {
                seen = Some(revision);
                for event in notices {
                    json(stream, b'n', &*event)?;
                    sent = Instant::now();
                }
                let current = self.activity(revision);
                if previous
                    .as_ref()
                    .is_none_or(|last| last.metadata.version != current.metadata.version)
                {
                    rows(stream, b'm', &current.metadata.terminals)?;
                    json(stream, b'z', current.metadata.version)?;
                    sent = Instant::now();
                }
                if previous
                    .as_ref()
                    .is_none_or(|last| last.programs != current.programs)
                {
                    rows(stream, b'a', &current.programs)?;
                    frame::write_frame(stream, b'x', &[])?;
                    sent = Instant::now();
                }
                previous = Some(current);
            }

            if sent.elapsed() >= ACTIVITY_HEARTBEAT {
                frame::write_frame(stream, b'h', &[])?;
                sent = Instant::now();
            }
        }

        Ok(())
    }
}
