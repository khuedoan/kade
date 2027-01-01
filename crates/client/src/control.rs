//! Keep one client subscription alive across window changes.

use crate::host::Host;
use crate::{Error, Result, Stream, api};
use kade_protocol::api::client::prompt::{
    CLIENT_PROMPT, ClientPrompt, PROMPT_DISMISS, PROMPT_POLL, PromptAnswer,
};
use kade_protocol::api::client::{
    ClientAction, ClientSubscription, INTERACTION_BATCH, INTERACTION_POLL, Interaction,
    InteractionKind,
};
use kade_protocol::api::framing;
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, ClientRequest};
use kade_protocol::{ErrorCode, ProcessRef, Rejection, frame};
use std::fmt::Display;
use std::sync::{Arc, Mutex, Once, Weak, mpsc};
use std::time::{Duration, Instant};
use std::{result, thread};

type Target = Mutex<async_channel::Sender<Delivery>>;

/// The client permitted to receive requests on this host.
pub struct Registration {
    name: String,
    target: Arc<Target>,
    events: Option<mpsc::SyncSender<Interaction>>,
}

/// A request from an authorized host. The receiving view applies its own policy.
pub enum Request {
    /// Perform one action in the current window.
    Action(ClientAction),
    /// Show a validated prompt. Closing the receiver dismisses the prompt.
    Prompt(ClientPrompt, async_channel::Sender<PromptAnswer>),
}

/// One queued request, valid only while its original registration is active.
pub struct Delivery {
    active: Weak<Target>,
    request: Request,
    deadline: Instant,
    reply: Reply,
}

#[derive(Debug, thiserror::Error)]
enum Refusal {
    #[error("Client control stopped")]
    Stopped,
    #[error("Desktop request expired")]
    Expired,
    #[error("Desktop unavailable")]
    Unavailable,
    #[error("No reply from desktop")]
    Timeout,
    #[error("{0}")]
    Rejected(String),
}

type Outcome = result::Result<(), Refusal>;

/// A single response to the caller. Dropping it cancels the request.
pub struct Reply(mpsc::SyncSender<Outcome>);

impl Reply {
    /// Send only the public diagnostic when the user interface refuses an action.
    pub fn finish(self, result: result::Result<(), impl Display>) {
        let outcome = result.map_err(|error| Refusal::Rejected(error.to_string()));
        if matches!(self.0.send(outcome), Err(mpsc::SendError(Ok(())))) {
            tracing::debug!("Client request finished after the caller stopped waiting");
        }
    }
}

impl Registration {
    /// Accept commands until the registration is dropped or the grant is revoked.
    #[must_use]
    pub fn start(
        host: Host,
        name: String,
        report: bool,
        tx: async_channel::Sender<Delivery>,
    ) -> Self {
        let target = Arc::new(Mutex::new(tx));
        let active = Arc::downgrade(&target);
        let (events, interactions) = report
            .then(|| mpsc::sync_channel(INTERACTION_BATCH))
            .unzip();
        let registration = Self {
            name: name.clone(),
            target,
            events,
        };

        thread::spawn(move || {
            let report_failure = Once::new();
            while active.strong_count() > 0 && !host.access_denied() {
                if !host.control_ready() {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                }

                if listen(&host, &name, &active, interactions.as_ref()).is_err()
                    && active.strong_count() > 0
                {
                    report_failure.call_once(|| {
                        tracing::debug!("Client control disconnected. Retrying");
                    });
                }

                thread::sleep(Duration::from_secs(2));
            }
        });

        registration
    }

    /// Test if this registration has the requested name and event policy.
    #[must_use]
    pub fn matches(&self, name: Option<&str>, report: bool) -> bool {
        Some(self.name.as_str()) == name && self.events.is_some() == report
    }

    /// Queue a report when the host requested events and has room in its inbox.
    pub fn report(&self, kind: InteractionKind, pane: &str, process: ProcessRef) {
        if let Some(tx) = &self.events {
            drop(tx.try_send(Interaction {
                kind,
                pane: pane.to_owned(),
                process,
            }));
        }
    }

    /// Direct subsequent requests to the new window for the same host.
    ///
    /// # Panics
    /// A previous transfer panicked while holding the target lock.
    pub fn retarget(&self, tx: async_channel::Sender<Delivery>) {
        *self.target.lock().expect("client control target") = tx;
    }
}

impl Delivery {
    /// Reject expired requests and requests that reached a previous view.
    #[must_use]
    pub fn accept(self, registration: Option<&Registration>) -> Option<(Request, Reply)> {
        self.accept_at(registration, Instant::now())
    }

    fn accept_at(
        self,
        registration: Option<&Registration>,
        now: Instant,
    ) -> Option<(Request, Reply)> {
        let refusal = if now >= self.deadline {
            Refusal::Expired
        } else if !registration.is_some_and(|reg| self.active.ptr_eq(&Arc::downgrade(&reg.target)))
        {
            Refusal::Stopped
        } else {
            return Some((self.request, self.reply));
        };
        let _sent = self.reply.0.send(Err(refusal));
        None
    }

    fn dispatch(target: &Weak<Target>, request: Request) -> Outcome {
        let deadline = Instant::now() + Duration::from_secs(4);
        Self::enqueue(target, request, deadline)?
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| Refusal::Timeout)?
    }

    fn enqueue(
        target: &Weak<Target>,
        request: Request,
        deadline: Instant,
    ) -> result::Result<mpsc::Receiver<Outcome>, Refusal> {
        let (reply, result) = mpsc::sync_channel(1);
        target
            .upgrade()
            .ok_or(Refusal::Stopped)?
            .lock()
            .expect("client control target")
            .try_send(Self {
                request,
                active: Weak::clone(target),
                deadline,
                reply: Reply(reply),
            })
            .map_err(|_| Refusal::Unavailable)?;
        Ok(result)
    }
}

fn subscribe(
    host: &Host,
    name: &str,
    interactions: Option<&mpsc::Receiver<Interaction>>,
) -> Result<Stream> {
    let mut link = host.control(Duration::from_secs(10))?;
    let subscription = interactions.map_or(ClientSubscription::ControlOnly, |rx| {
        for _ in rx.try_iter().take(INTERACTION_BATCH) {}
        ClientSubscription::WithInteractions
    });
    api::probe(&mut *link.read, &mut *link.write)?;
    framing::write_command(
        &mut *link.write,
        &ApiRequest::Client(ClientRequest::Subscribe {
            client: name.into(),
            subscription,
        }),
    )?;
    Ok(link)
}

fn listen(
    host: &Host,
    name: &str,
    active: &Weak<Target>,
    interactions: Option<&mpsc::Receiver<Interaction>>,
) -> Result<()> {
    let mut link = subscribe(host, name, interactions)?;
    let mut pending: Option<async_channel::Receiver<PromptAnswer>> = None;

    while active.strong_count() > 0 {
        let (kind, bytes) = frame::read_frame(&mut *link.read)?;
        if active.strong_count() == 0 {
            break;
        }

        match kind {
            b'h' if bytes.is_empty() => (),
            INTERACTION_POLL if bytes.is_empty() => {
                let rx = interactions.ok_or(Error::UnexpectedReply)?;
                let batch: Vec<_> = rx.try_iter().take(INTERACTION_BATCH).collect();
                frame::write_frame(
                    &mut *link.write,
                    INTERACTION_POLL,
                    &serde_json::to_vec(&batch)?,
                )?;
            }

            PROMPT_DISMISS if bytes.is_empty() => pending = None,
            PROMPT_POLL if bytes.is_empty() => {
                let response = pending.as_ref().ok_or(Error::UnexpectedReply)?.try_recv();
                match response {
                    Ok(answer) => {
                        pending = None;
                        frame::write_message(
                            &mut *link.write,
                            b'm',
                            &serde_json::to_vec(&answer)?,
                        )?;
                    }
                    Err(async_channel::TryRecvError::Closed) => {
                        pending = None;
                        frame::write_frame(&mut *link.write, b'c', &[])?;
                    }
                    Err(async_channel::TryRecvError::Empty) => {
                        frame::write_frame(&mut *link.write, b'h', &[])?;
                    }
                }
            }

            COMMAND | CLIENT_PROMPT => {
                let request = if kind == CLIENT_PROMPT {
                    if pending.is_some() {
                        return Err(Error::UnexpectedReply);
                    }
                    let bytes = frame::read_message(&mut *link.read, bytes)?;
                    let prompt: ClientPrompt = serde_json::from_slice(&bytes)?;
                    if let Err(error) = prompt.validate() {
                        ErrorCode::InvalidRequest.write(&mut *link.write, &error.to_string())?;
                        continue;
                    }
                    let (answer, responses) = async_channel::bounded(1);
                    pending = Some(responses);
                    Request::Prompt(prompt, answer)
                } else {
                    Request::Action(serde_json::from_slice(&bytes)?)
                };

                match Delivery::dispatch(active, request) {
                    Ok(()) => frame::write_frame(&mut *link.write, b'x', &[])?,
                    Err(error) => {
                        if kind == CLIENT_PROMPT {
                            pending = None;
                        }
                        ErrorCode::Rejected.write(&mut *link.write, &error.to_string())?;
                    }
                }
            }

            b'e' => return Err(Rejection::decode(&bytes)?.into()),
            _ => return Err(Error::UnexpectedReply),
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests;
