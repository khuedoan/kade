use crate::admission::Admission;
use crate::blocks::ExternalReply;
use crate::blocks::terminal::ProcessEvent;
use crate::{Error, Result, Server, ports};

use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::block::external::{ExternalFields, ExternalName};
use kade_protocol::api::client::Interaction;
pub(crate) use kade_protocol::api::event::PaneChange;
use kade_protocol::api::event::{
    ClientChange, ClientEvent, ClientRegistration, Event, InteractionDetails, PaneEvent,
    ProviderEvent, SessionChange, SessionEvent,
};
use kade_protocol::api::session::SessionView;
use kade_protocol::frame;
use kade_session::{BlockId, ProcessRef, SessionId};
use kade_transport::local::UnixStream as Stream;
use serde::Deserialize;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Subscriber {
    sender: flume::Sender<Arc<[u8]>>,
    local: bool,
}

#[derive(Default)]
pub(super) struct Events(Mutex<Vec<Subscriber>>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderEmission {
    pub(crate) name: ExternalName,
    pub(crate) payload: ExternalFields,
}

pub(crate) enum WorkspaceEvent {
    SessionCreated(SessionView),
    SessionRenamed(SessionView),
    SessionDeleted(SessionView),
    SessionClosed(SessionView),
    SessionRestored(SessionView),
    Pane {
        binding: TerminalBinding,
        session: Option<SessionId>,
        change: PaneChange,
    },
}

impl Events {
    pub(super) fn workspace(&self, change: WorkspaceEvent) {
        self.publish(|| {
            let (view, change) = match change {
                WorkspaceEvent::SessionCreated(view) => (view, SessionChange::Created),
                WorkspaceEvent::SessionRenamed(view) => (view, SessionChange::Renamed),
                WorkspaceEvent::SessionDeleted(view) => (view, SessionChange::Deleted),
                WorkspaceEvent::SessionClosed(view) => (view, SessionChange::Closed),
                WorkspaceEvent::SessionRestored(view) => (view, SessionChange::Restored),
                WorkspaceEvent::Pane {
                    binding,
                    session,
                    change,
                } => {
                    return Event::Pane(PaneEvent {
                        pane: binding.name,
                        process: binding.process,
                        session,
                        details: change,
                    });
                }
            };
            Event::Session(SessionEvent {
                session: view.id,
                name: view.name,
                change,
            })
        });
    }

    pub(super) fn provider(
        &self,
        block: BlockId,
        session: Option<SessionId>,
        reply: ExternalReply,
    ) {
        for event in reply.events {
            self.publish(|| {
                Event::Provider(ProviderEvent {
                    block,
                    session,
                    provider: reply.provider.clone(),
                    name: event.name,
                    payload: event.payload,
                })
            });
        }
    }

    fn publish(&self, make: impl FnOnce() -> Event) {
        let mut subscribers = self.0.lock().expect("event subscribers");
        if subscribers.is_empty() {
            return;
        }

        let event = make();
        let local = matches!(event, Event::Provider(_));
        if local && !subscribers.iter().any(|subscriber| subscriber.local) {
            return;
        }

        let bytes: Arc<[u8]> = serde_json::to_vec(&event)
            .expect("workspace event fields serialize")
            .into();
        subscribers.retain(|subscriber| {
            if local && !subscriber.local {
                !subscriber.sender.is_disconnected()
            } else {
                subscriber.sender.try_send(Arc::clone(&bytes)).is_ok()
            }
        });
    }

    pub(super) fn client(&self, change: ClientChange, source: &ClientRegistration) {
        self.publish(|| {
            Event::Client(ClientEvent {
                source: source.clone(),
                change,
            })
        });
    }

    pub(super) fn interaction(
        &self,
        source: &ClientRegistration,
        event: Interaction,
        session: Option<SessionId>,
    ) {
        self.publish(|| {
            Event::Interaction(PaneEvent {
                pane: event.pane,
                process: event.process,
                session,
                details: InteractionDetails {
                    source: source.clone(),
                    kind: event.kind,
                },
            })
        });
    }

    pub(super) fn terminal(
        &self,
        pane: &str,
        process: ProcessRef,
        session: Option<SessionId>,
        event: ProcessEvent<'_>,
    ) {
        self.publish(|| {
            let details = match event {
                ProcessEvent::Focused(attachment) => PaneChange::PaneFocused { attachment },
                ProcessEvent::OwnerChanged(controller) => PaneChange::OwnerChanged { controller },
                ProcessEvent::Resized(grid) => PaneChange::PaneResized {
                    rows: grid.rows,
                    cols: grid.columns,
                },
                ProcessEvent::Started => PaneChange::PaneCreated,
                ProcessEvent::Bell => PaneChange::Bell,
                ProcessEvent::Title(title) => PaneChange::TitleChanged {
                    title: bounded(title).to_owned(),
                },
                ProcessEvent::Pwd(pwd) => PaneChange::PwdChanged {
                    pwd: bounded(pwd).to_owned(),
                },
                ProcessEvent::Progress(progress) => PaneChange::ProgressChanged { progress },
                ProcessEvent::Exited(code) => PaneChange::ChildExit { code },
                ProcessEvent::Status | ProcessEvent::Notice(_) => {
                    unreachable!("activity stream event")
                }
            };

            Event::Pane(PaneEvent {
                pane: pane.to_owned(),
                process,
                session,
                details,
            })
        });
    }
}

// Even a JSON control character can take six bytes on the wire.
fn bounded(text: &str) -> &str {
    &text[..text.floor_char_boundary(2048)]
}

impl Server {
    pub(super) fn subscribe_events(
        &self,
        stream: &mut Stream,
        access: &Admission,
        ports: Option<&ProcessRef>,
    ) -> Result<()> {
        let mut watch = ports
            .map(|&process| {
                let state = self.sessions.read();
                let terminal = state.visible_terminal(process)?;
                Ok::<_, Error>((terminal.binding.clone(), Arc::clone(&terminal.value)))
            })
            .transpose()?;
        let mut previous = None;
        let mut poll = Instant::now();

        let (send, receive) = flume::bounded(128);
        {
            let mut subscribers = self.events.0.lock().expect("event subscribers");
            subscribers.retain(|subscriber| !subscriber.sender.is_disconnected());
            subscribers.push(Subscriber {
                sender: send,
                local: matches!(access, Admission::Local),
            });
        }
        frame::write_frame(stream, b'r', &[])?;

        while !self.stopping.load(Ordering::Relaxed) {
            if let Some((terminal, shell)) = &watch
                && Instant::now() >= poll
            {
                let ports = ports::list(shell);
                if previous.as_ref() != Some(&ports) {
                    let event = PaneEvent {
                        pane: terminal.name.clone(),
                        process: terminal.process,
                        session: self.sessions.read().pane_session(terminal.process),
                        details: PaneChange::PortsChanged {
                            ports: ports.clone(),
                        },
                    };
                    frame::write_message(stream, b'm', &serde_json::to_vec(&event)?)?;
                    previous = Some(ports);
                }

                if shell.finished().is_some() && previous.as_ref().is_some_and(Vec::is_empty) {
                    watch = None;
                }
                poll = Instant::now() + Duration::from_secs(1);
            }

            let wait = if watch.is_some() {
                poll.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(5)
            };
            match receive.recv_timeout(wait) {
                Ok(bytes) => frame::write_message(stream, b'm', &bytes)?,
                Err(flume::RecvTimeoutError::Timeout) => frame::write_frame(stream, b'h', &[])?,
                Err(flume::RecvTimeoutError::Disconnected) => return Err(Error::EventsFull),
            }
        }

        Ok(())
    }
}
