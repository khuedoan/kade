use super::Rig;
use super::catalog::View;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_client::api;
use kade_client::terminal::viewer::KEY_EVENT_CAPACITY;
use kade_protocol::api::framing::{COMMAND, PROBE};
use kade_protocol::api::request::ApiRequest;
use kade_protocol::api::window::WindowView;
use kade_protocol::frame;
use kade_protocol::terminal::{
    FIT, FOCUS_REPORT, INTENT, Intent, KeyAction, MouseAction, MouseButton, VIEW_PROGRESS,
    ViewInput,
};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;
use std::{fs, io, slice, thread};

#[derive(Clone, Copy)]
enum Interruption {
    Snapshot,
    Reconnect,
    Write,
}

pub(super) struct Proxy {
    socket: PathBuf,
    original: PathBuf,
    listener: UnixListener,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Err(error) = fs::rename(&self.original, &self.socket) {
            eprintln!(
                "Cannot restore test socket {}: {error}",
                self.socket.display()
            );
        }
    }
}

impl Proxy {
    fn try_new(rig: &Rig) -> Result<Self> {
        Self::replace(rig.local_endpoint())
    }

    pub(super) fn replace(socket: PathBuf) -> Result<Self> {
        let original = socket.with_extension("original");
        fs::rename(&socket, &original)?;

        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(error) => {
                fs::rename(&original, &socket)
                    .with_context(|| format!("Restore socket after bind failed. {error}"))?;
                return Err(error.into());
            }
        };

        Ok(Self {
            socket,
            original,
            listener,
        })
    }

    pub(super) fn next_connection(&self) -> Result<UnixStream> {
        ensure!(
            fixture::readable(&self.listener, 12000)?,
            "Missing PTY connection"
        );

        let (desktop, _) = self.listener.accept()?;
        desktop.set_read_timeout(Some(WAIT))?;
        Ok(desktop)
    }

    pub(super) fn forward_viewer(&self) -> Result<()> {
        use kade_protocol::terminal::{Address, AttachMode, AttachRequest, BOUND};

        let mut desktop = self.next_connection()?;
        let (op, payload) = frame::read_frame(&mut desktop)?;
        ensure!(op == BOUND, "A second window opened a second subscription");
        ensure!(matches!(
            AttachRequest::decode(&payload)?,
            AttachRequest::Open {
                address: Address::Bound(_),
                mode: AttachMode::Watch,
                ..
            }
        ));
        let mut host = UnixStream::connect(&self.original)?;
        frame::write_frame(&mut host, op, &payload)?;
        relay(desktop, host)
    }

    pub(super) fn expect_idle(self) -> Result<()> {
        ensure!(
            !fixture::readable(&self.listener, 0)?,
            "Unexpected extra subscription"
        );
        Ok(())
    }

    fn change_build(self) -> Result<()> {
        let mut desktop = self.next_connection()?;
        let mut check: serde_json::Value = serde_json::from_reader(&desktop)?;
        check["Check"]["build"]["version"] = "different".into();
        let mut server = UnixStream::connect(&self.original)?;
        server.set_read_timeout(Some(WAIT))?;
        serde_json::to_writer(&server, &check)?;
        server.shutdown(Shutdown::Write)?;
        io::copy(&mut server, &mut desktop)?;
        Ok(())
    }

    pub(super) fn workspace_request(self) -> Result<(UnixStream, ApiRequest)> {
        let mut client = self.next_connection()?;
        ensure!(frame::read_frame(&mut client)?.0 == PROBE);

        let server = UnixStream::connect(&self.original)?;
        let info = api::probe(&mut &server, &mut &server)?;
        frame::write_frame(&mut client, PROBE, &serde_json::to_vec(&info)?)?;

        let (op, data) = frame::read_frame(&mut client)?;
        ensure!(op == COMMAND);
        Ok((client, serde_json::from_slice(&data)?))
    }

    fn terminal(&self) -> Result<(UnixStream, Vec<u8>)> {
        use kade_protocol::terminal::{AttachMode, AttachRequest, BOUND};

        loop {
            let mut desktop = self.next_connection()?;
            let (op, name) = frame::read_frame(&mut desktop)?;
            if op == BOUND
                && matches!(
                    AttachRequest::decode(&name)?,
                    AttachRequest::Open {
                        mode: AttachMode::Active | AttachMode::Watch,
                        ..
                    }
                )
            {
                return Ok((desktop, name));
            }
            let mut host = UnixStream::connect(&self.original)?;
            frame::write_frame(&mut host, op, &name)?;
            relay(desktop, host)?;
        }
    }

    fn accept(&self) -> Result<(UnixStream, UnixStream)> {
        use kade_protocol::terminal::{BOUND, CURSOR};

        let (mut desktop, name) = self.terminal()?;
        let mut host = UnixStream::connect(&self.original)?;
        host.set_read_timeout(Some(WAIT))?;
        frame::write_frame(&mut host, BOUND, &name)?;

        let (kind, address) = frame::read_frame(&mut host)?;
        ensure!(kind == BOUND);
        frame::write_frame(&mut desktop, kind, &address)?;
        let (op, cursor) = frame::read_frame(&mut host)?;
        ensure!(op == CURSOR);
        frame::write_frame(&mut desktop, op, &cursor)?;

        Ok((host, desktop))
    }
}

fn relay(desktop: UnixStream, host: UnixStream) -> Result<()> {
    desktop.set_read_timeout(None)?;
    for (mut from, mut to) in [(desktop.try_clone()?, host.try_clone()?), (host, desktop)] {
        thread::spawn(move || {
            drop(io::copy(&mut from, &mut to));
            drop(to.shutdown(Shutdown::Write));
        });
    }
    Ok(())
}

fn forward_until(host: &mut UnixStream, desktop: &mut UnixStream, marker: u8) -> Result<()> {
    loop {
        let (op, bytes) = frame::read_frame(host)?;
        frame::write_frame(desktop, op, &bytes)?;

        if op == marker {
            return Ok(());
        }
    }
}

fn next_view_message(desktop: &mut UnixStream) -> Result<(u8, Vec<u8>)> {
    loop {
        let (op, data) = frame::read_frame(desktop)?;
        if !matches!(op, b'f' | FIT | FOCUS_REPORT) {
            return Ok((op, data));
        }
    }
}

fn next_input(desktop: &mut UnixStream) -> Result<Intent> {
    loop {
        let (op, data) = next_view_message(desktop)?;
        match op {
            INTENT => {
                let message = frame::read_message(desktop, data)?;
                let view = serde_json::from_slice::<ViewInput>(&message)?;
                match view.intent {
                    Intent::Mouse {
                        action: MouseAction::Motion(None),
                        ..
                    } => (),
                    Intent::Key(key) if key.action == KeyAction::Release => (),
                    intent => return Ok(intent),
                }
            }
            _ => anyhow::bail!("Unexpected client frame {op}"),
        }
    }
}
