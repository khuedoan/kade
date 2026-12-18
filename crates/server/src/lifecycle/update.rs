//! Manage the host on a private socket separate from the published workspace stream.

use crate::session::{Sessions, StopCondition};
use crate::{Error, Result, Server, StartMode};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::update::{ConfigReload, ReloadOutcome, Reply, Request, Update, build};
use kade_transport::local::{UnixListener, UnixStream};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

const MAX_REQUEST_BYTES: usize = 4096;
const EXCHANGE_TIMEOUT: Duration = Duration::from_millis(250);
const STOP_POLL_INTERVAL: Duration = Duration::from_secs(1);

pub(super) struct Inbox<'a> {
    listener: &'a UnixListener,
    pending: Option<Reading>,
    generation: u64,
    reload_slot: Arc<()>,
}

struct Reading {
    stream: UnixStream,
    bytes: Vec<u8>,
    deadline: Instant,
}

struct Message {
    stream: UnixStream,
    request: Request,
}

#[derive(Clone, Copy)]
pub(super) enum Watch<'a> {
    Accept(&'a UnixListener),
    Read(&'a UnixStream, Instant),
}

impl Watch<'_> {
    pub(super) fn timeout(self) -> Duration {
        match self {
            Self::Accept(_) => STOP_POLL_INTERVAL,
            Self::Read(_, deadline) => deadline.saturating_duration_since(Instant::now()),
        }
    }
}

impl<'a> Inbox<'a> {
    pub(super) fn new(listener: &'a UnixListener) -> Self {
        Self {
            listener,
            pending: None,
            generation: 1,
            reload_slot: Arc::new(()),
        }
    }

    pub(super) const fn watch(&self) -> Watch<'_> {
        match &self.pending {
            Some(input) => Watch::Read(&input.stream, input.deadline),
            None => Watch::Accept(self.listener),
        }
    }

    fn receive(&mut self) -> Result<Option<Message>> {
        let mut input = if let Some(pending) = self.pending.take() {
            pending
        } else {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            stream.set_nonblocking(true)?;
            Reading {
                stream,
                bytes: Vec::new(),
                deadline: Instant::now() + EXCHANGE_TIMEOUT,
            }
        };

        let mut buffer = [0; 1024];
        loop {
            if Instant::now() >= input.deadline {
                return Err(io::Error::from(ErrorKind::TimedOut).into());
            }
            match input.stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    if input.bytes.len() + n > MAX_REQUEST_BYTES {
                        return Err(io::Error::from(ErrorKind::InvalidData).into());
                    }
                    input.bytes.extend_from_slice(&buffer[..n]);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    self.pending = Some(input);
                    return Ok(None);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Some(Message {
            request: serde_json::from_slice(&input.bytes)?,
            stream: input.stream,
        }))
    }

    fn reload(&mut self, sessions: &Arc<Sessions>, mut stream: UnixStream) -> Result<()> {
        if Arc::strong_count(&self.reload_slot) > 1 {
            let report = ConfigReload {
                generation: self.generation,
                outcome: ReloadOutcome::Busy,
            };
            stream.write_all(&serde_json::to_vec(&Reply::Config(report))?)?;
            return Ok(());
        }

        let permit = Arc::clone(&self.reload_slot);
        let generation = self.generation + 1;
        let sessions = Arc::downgrade(sessions);
        thread::Builder::new().name("kade-config".into()).spawn(move || {
            let reply = match apply_settings(&sessions) {
                Ok(outcome) => Reply::Config(ConfigReload { generation, outcome }),
                Err(error) => {
                    tracing::warn!(code = ?error.code(), "Cannot apply host settings");
                    Reply::Failed
                }
            };
            drop(permit);
            if let Err(error) = serde_json::to_writer(&mut stream, &reply) {
                tracing::warn!(kind = ?error.io_error_kind(), "Cannot send configuration result");
            }
        })?;
        self.generation = generation;
        Ok(())
    }
}

fn apply_settings(sessions: &Weak<Sessions>) -> Result<ReloadOutcome> {
    let config = match super::settings() {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(code = ?error.code(), "Cannot load host settings");
            return Ok(ReloadOutcome::Invalid);
        }
    };
    let sessions = sessions.upgrade().ok_or(Error::Stopping)?;
    Ok(if sessions.try_reload(config)? {
        ReloadOutcome::Applied
    } else {
        ReloadOutcome::Busy
    })
}

impl Server {
    pub(super) fn management_request(
        &self,
        inbox: &mut Inbox<'_>,
        mode: StartMode,
        connections: usize,
    ) -> Result<Option<UnixStream>> {
        let Some(Message {
            mut stream,
            request,
        }) = inbox.receive()?
        else {
            return Ok(None);
        };
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(EXCHANGE_TIMEOUT))?;
        let desktop = matches!(mode, StartMode::Desktop);
        let owns = |name: &[u8]| {
            self.socket
                .file_name()
                .is_some_and(|file| file.as_encoded_bytes() == name)
        };
        let mut respond = |reply: Reply| -> Result<Option<UnixStream>> {
            stream.write_all(&serde_json::to_vec(&reply)?)?;
            Ok(None)
        };
        let (condition, required) = match request {
            Request::ReloadConfig(target) => {
                if target.protocol != WORKSPACE_PROTOCOL || !owns(&target.socket_name) {
                    return respond(Reply::Failed);
                }
                inbox.reload(&self.sessions, stream)?;
                return Ok(None);
            }
            Request::Stop {
                socket_name,
                if_idle,
            } => {
                if !owns(&socket_name) {
                    return respond(Reply::Failed);
                }
                if if_idle {
                    (StopCondition::Idle, false)
                } else {
                    (StopCondition::Confirmed, false)
                }
            }
            Request::Check {
                protocol,
                build: client,
            } => {
                let required = protocol != WORKSPACE_PROTOCOL;
                if !desktop || (!required && client == build()) {
                    return respond(Reply::Current);
                }
                (StopCondition::IdleForUpdate, required)
            }
            Request::Confirm { epoch } => {
                if !desktop || epoch != self.epoch {
                    return respond(Reply::Failed);
                }
                (StopCondition::Confirmed, false)
            }
        };

        let confirmed = matches!(condition, StopCondition::Confirmed);
        if confirmed || connections == 0 {
            match self.sessions.try_stop(condition) {
                Ok(true) => return Ok(Some(stream)),
                Ok(false) if confirmed => return respond(Reply::Failed),
                Ok(false) => (),
                Err(error) => {
                    respond(Reply::Failed)?;
                    return Err(error);
                }
            }
        }
        respond(Reply::Busy(Update {
            epoch: self.epoch,
            required,
        }))
    }
}

pub(crate) fn stopped(mut stream: UnixStream) -> Result<()> {
    stream.write_all(&serde_json::to_vec(&Reply::Stopped)?)?;
    Ok(())
}
