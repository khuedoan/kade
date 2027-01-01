use crate::{Server, fresh_id};
use kade_protocol::api::client::prompt::{
    CLIENT_PROMPT, ClientPrompt, PROMPT_DISMISS, PROMPT_POLL, PromptAnswer, PromptError,
};
use kade_protocol::api::client::{
    ClientAction, ClientSubscription, INTERACTION_BATCH, INTERACTION_POLL, Interaction,
    InteractionKind,
};
use kade_protocol::api::event::{ClientChange, ClientRegistration};
use kade_protocol::api::framing::COMMAND;
use kade_protocol::{InvalidRejection, RegistrationId, Rejection, frame, terminal};
use kade_transport::local::{UnixStream as Stream, listener};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{io, result};

/// Failure during a desktop command, subscription or prompt.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The control stream failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The client message does not match its schema.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The prompt is invalid.
    #[error(transparent)]
    Prompt(#[from] PromptError),
    /// The desktop sent an invalid rejection.
    #[error(transparent)]
    InvalidRejection(#[from] InvalidRejection),
    /// The selected client is absent.
    #[error("No such Kade desktop client")]
    Missing,
    /// No client accepts commands.
    #[error("No Kade desktop has enabled client control")]
    Disabled,
    /// More than one client accepts commands.
    #[error("Specify --client NAME when several clients are connected")]
    Ambiguous,
    /// The command queue is full.
    #[error("Kade desktop is busy")]
    Busy,
    /// The desktop stopped before it could answer.
    #[error("Kade desktop disconnected")]
    Disconnected,
    /// The desktop did not answer before the deadline.
    #[error("No response from Kade desktop")]
    Timeout,
    /// The client name is invalid.
    #[error("Invalid client name")]
    Name,
    /// The client name is already registered.
    #[error("Client name is already in use")]
    Duplicate,
    /// A response does not match the outstanding request.
    #[error("Invalid {0}")]
    Invalid(&'static str),
    /// The desktop refused the action but kept the connection open.
    #[error("Kade desktop: {0}")]
    Refused(#[source] Rejection),
}

type Result<T> = result::Result<T, ClientError>;

#[derive(Default)]
pub(super) struct Clients(Mutex<BTreeMap<String, flume::Sender<Call>>>);

enum Call {
    Action {
        request: ClientAction,
        reply: flume::Sender<Option<Rejection>>,
    },
    Prompt(Question),
}

struct Question {
    prompt: Arc<ClientPrompt>,
    reply: flume::Sender<Option<PromptAnswer>>,
}

impl Clients {
    pub(super) fn names(&self) -> Vec<String> {
        self.0.lock().expect("clients").keys().cloned().collect()
    }

    pub(super) fn send(&self, name: Option<&str>, request: ClientAction) -> Result<()> {
        let (reply, result) = flume::bounded(1);

        {
            let clients = self.0.lock().expect("clients");
            let target = if let Some(name) = name {
                clients.get(name).ok_or(ClientError::Missing)?
            } else {
                if clients.len() > 1 {
                    return Err(ClientError::Ambiguous);
                }

                clients.values().next().ok_or(ClientError::Disabled)?
            };

            target
                .try_send(Call::Action { request, reply })
                .map_err(|error| match error {
                    flume::TrySendError::Full(_) => ClientError::Busy,
                    flume::TrySendError::Disconnected(_) => ClientError::Disconnected,
                })?;
        }

        match result.recv_timeout(Duration::from_secs(12)) {
            Ok(None) => Ok(()),
            Ok(Some(rejection)) => Err(ClientError::Refused(rejection)),
            Err(flume::RecvTimeoutError::Timeout) => Err(ClientError::Timeout),
            Err(flume::RecvTimeoutError::Disconnected) => Err(ClientError::Disconnected),
        }
    }

    pub(super) fn prompt(
        &self,
        stream: &mut Stream,
        name: Option<&str>,
        prompt: ClientPrompt,
        stopping: &AtomicBool,
    ) -> Result<()> {
        prompt.validate()?;

        let prompt = Arc::new(prompt);
        let (reply, responses) = flume::bounded(1);
        let mut found = false;

        {
            let clients = self.0.lock().expect("clients");
            for (client, target) in clients.iter() {
                if name.is_some_and(|name| name != client) {
                    continue;
                }

                let question = Question {
                    prompt: Arc::clone(&prompt),
                    reply: reply.clone(),
                };
                match target.try_send(Call::Prompt(question)) {
                    Ok(()) | Err(flume::TrySendError::Full(_)) => found = true,
                    Err(flume::TrySendError::Disconnected(_)) => (),
                }
            }
        }
        drop(reply);

        let deadline = Instant::now() + Duration::from_secs(prompt.timeout().into());
        let result = loop {
            match responses.recv_timeout(Duration::from_secs(1)) {
                Ok(Some(value)) => break serde_json::json!({"value": value}),
                Ok(None) => break serde_json::json!({"reason": "cancelled"}),
                Err(flume::RecvTimeoutError::Disconnected) => {
                    break serde_json::json!({"reason": if found { "busy" } else { "unavailable" }});
                }
                Err(flume::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline || stopping.load(Ordering::Relaxed) {
                        break serde_json::json!({"reason": "timeout"});
                    }

                    frame::write_frame(stream, b'h', &[])?;
                }
            }
        };

        drop(responses);
        frame::write_message(stream, b'm', &serde_json::to_vec(&result)?)?;
        Ok(frame::write_frame(stream, b'x', &[])?)
    }

    pub(super) fn subscribe(
        &self,
        stream: &mut Stream,
        name: &str,
        server: &Server,
        subscription: ClientSubscription,
    ) -> Result<()> {
        if !terminal::valid_name(name) {
            return Err(ClientError::Name);
        }

        listener::limit(stream.set_read_timeout(Some(Duration::from_secs(5))))?;
        let (tx, rx) = flume::bounded(1);
        let source = {
            let mut clients = self.0.lock().expect("clients");
            if clients.contains_key(name) {
                return Err(ClientError::Duplicate);
            }
            let source = ClientRegistration {
                id: RegistrationId(fresh_id()),
                name: name.to_owned(),
            };
            clients.insert(source.name.clone(), tx);
            server.events.client(ClientChange::Connected, &source);
            drop(clients);
            source
        };

        let result = serve(stream, &rx, &server.stopping, |stream| match subscription {
            ClientSubscription::ControlOnly => Ok(frame::write_frame(stream, b'h', &[])?),
            ClientSubscription::WithInteractions => poll_interactions(stream, &source, server),
        });

        {
            let mut clients = self.0.lock().expect("clients");
            clients.remove(name);
            server.events.client(ClientChange::Disconnected, &source);
            drop(clients);
        }

        result
    }
}

fn poll_interactions(
    stream: &mut Stream,
    source: &ClientRegistration,
    server: &Server,
) -> Result<()> {
    frame::write_frame(stream, INTERACTION_POLL, &[])?;
    let (op, bytes) = frame::read_frame(stream)?;
    if op != INTERACTION_POLL {
        return Err(ClientError::Invalid("client event response"));
    }

    let batch: Vec<Interaction> = serde_json::from_slice(&bytes)?;
    if batch.len() > INTERACTION_BATCH
        || batch.iter().any(|event| !terminal::valid_name(&event.pane))
    {
        return Err(ClientError::Invalid("desktop events"));
    }

    for event in batch {
        if matches!(event.kind, InteractionKind::ClipboardPaste) {
            continue;
        }
        let session = server.sessions.read().pane_session(event.process);
        server.events.interaction(source, event, session);
    }

    Ok(())
}

fn serve(
    stream: &mut Stream,
    rx: &flume::Receiver<Call>,
    stopping: &AtomicBool,
    heartbeat: impl Fn(&mut Stream) -> Result<()>,
) -> Result<()> {
    frame::write_frame(stream, b'h', &[])?;
    let mut pending: Option<Question> = None;
    let mut next_poll = Instant::now();
    let mut next_heartbeat = next_poll + Duration::from_secs(1);

    while !stopping.load(Ordering::Relaxed) {
        let deadline = if pending.is_some() {
            next_poll.min(next_heartbeat)
        } else {
            next_heartbeat
        };
        let call = rx.recv_deadline(deadline);

        if pending.as_ref().is_some_and(|q| q.reply.is_disconnected()) {
            frame::write_frame(stream, PROMPT_DISMISS, &[])?;
            pending = None;
        }

        match call {
            Ok(Call::Action { request, reply }) if !reply.is_disconnected() => {
                frame::write_frame(stream, COMMAND, &serde_json::to_vec(&request)?)?;
                drop(reply.send(acknowledgement(stream)?));
            }
            Ok(Call::Prompt(q)) if pending.is_none() && !q.reply.is_disconnected() => {
                frame::write_message(stream, CLIENT_PROMPT, &serde_json::to_vec(&*q.prompt)?)?;
                if acknowledgement(stream)?.is_none() {
                    pending = Some(q);
                    next_poll = Instant::now() + Duration::from_millis(150);
                }
            }
            Err(flume::RecvTimeoutError::Disconnected) => break,
            _ => (),
        }

        if Instant::now() >= next_heartbeat {
            heartbeat(stream)?;
            next_heartbeat = Instant::now() + Duration::from_secs(1);
        }

        if Instant::now() >= next_poll
            && let Some(q) = pending.take()
        {
            frame::write_frame(stream, PROMPT_POLL, &[])?;
            let (op, bytes) = frame::read_frame(stream)?;
            let answer = match (op, bytes.as_slice()) {
                (b'h', []) => {
                    pending = Some(q);
                    next_poll = Instant::now() + Duration::from_millis(150);
                    continue;
                }
                (b'c', []) => None,
                (b'm', _) => {
                    let value = frame::read_message(stream, bytes)?;
                    let answer = serde_json::from_slice(&value)?;
                    if !(q.prompt.accepts(&answer)) {
                        return Err(ClientError::Invalid("desktop answer"));
                    }
                    Some(answer)
                }
                _ => return Err(ClientError::Invalid("prompt reply")),
            };

            drop(q.reply.try_send(answer));
        }
    }

    Ok(())
}

fn acknowledgement(stream: &mut Stream) -> Result<Option<Rejection>> {
    let (op, bytes) = frame::read_frame(stream)?;
    match (op, bytes.as_slice()) {
        (b'x', []) => Ok(None),
        (b'e', message) => {
            let rejection = Rejection::decode(message)?;
            let text = rejection.to_string();
            if text.len() > 512 || text.chars().any(char::is_control) {
                return Err(ClientError::Invalid("desktop error"));
            }
            Ok(Some(rejection))
        }
        _ => Err(ClientError::Invalid("desktop reply")),
    }
}
