//! Nonvisual resources share the terminal registry and the session Undo lifetime.

use crate::admission::{Admission, Caller};
use crate::blocks::{Service, ServiceReply};
use crate::session::store::{Claim, Start};
use crate::session::{Sessions, Workspace};
use crate::{Error, Result, Server, connection, fresh_id};
use kade_protocol::api::block::{
    BlockDescriptor, BlockMethod, BlockStream, CaptureFormat, CaptureRange, ServiceSpec,
    ServiceView,
};
use kade_protocol::frame;
use kade_session::{BlockId, RegisteredService, RequestId, SessionId};
use kade_transport::local::UnixStream as Stream;
use std::num::NonZeroU16;
use std::sync::Arc;

impl Workspace {
    pub(crate) fn services(&self, access: &Admission) -> impl Iterator<Item = ServiceView> {
        self.blocks
            .services()
            .filter(move |(_, service)| {
                service.value.visible_to(access) && self.check_session(service.scope.id()).is_ok()
            })
            .map(|(id, service)| service.value.view(id, service.scope.id()))
    }

    pub(crate) fn service(
        &self,
        access: &Admission,
        block: BlockId,
    ) -> Result<&RegisteredService<Service>> {
        let service = self
            .blocks
            .service(block)
            .filter(|service| service.value.visible_to(access))
            .ok_or(Error::Missing("service block"))?;
        self.check_session(service.scope.id())?;
        Ok(service)
    }

    pub(in crate::session) fn check_listener_port(&self, port: Option<NonZeroU16>) -> Result<()> {
        if let Some(port) = port
            && self
                .blocks
                .services()
                .any(|(_, service)| service.value.listener_port() == Some(port))
        {
            return Err(Error::Conflict(
                "A listener block already owns this loopback port",
            ));
        }
        Ok(())
    }

    pub(crate) fn release_services(&mut self, session: Option<SessionId>) {
        let ids: Vec<_> = self
            .blocks
            .services()
            .filter(|(_, service)| session.is_none() || service.scope.id() == session)
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            self.blocks.remove_service(id);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ServiceReceipt {
    block: BlockId,
}

pub(crate) struct CreateService {
    pub(crate) request_id: RequestId,
    pub(crate) session: Option<SessionId>,
    pub(crate) provider: ServiceSpec<Option<NonZeroU16>>,
}

impl Sessions {
    pub(crate) fn create_service(
        &self,
        access: &Admission,
        request: CreateService,
        acquire: impl FnOnce(Caller, ServiceSpec<Option<NonZeroU16>>) -> Result<Service>,
    ) -> Result<BlockDescriptor> {
        let CreateService {
            request_id,
            session,
            provider,
        } = request;
        if !access.allows(&provider) {
            return Err(Error::Conflict("This service is not authorized"));
        }
        let caller = access.caller();
        let claim = Claim::try_new(caller, request_id, (session, &provider))?;
        let requested_port = match provider {
            ServiceSpec::ListenTunnel { port } => port,
            _ => None,
        };
        let reservation = match self.reserve_service(&claim, session, requested_port)? {
            Start::Done(ServiceReceipt { block }) => {
                let state = self.read();
                let service = state.service(access, block)?;
                return Ok(service.value.view(block, service.scope.id()).into());
            }
            Start::New(reservation, ()) => reservation,
        };

        let service = acquire(caller, provider)?;
        let block = BlockId(fresh_id());
        let descriptor = service.view(block, session).into();
        reservation.complete(
            |edit| {
                edit.state().check_session(session)?;
                edit.insert_service(block, session, service)?;
                Ok(block)
            },
            |committed| ServiceReceipt {
                block: committed.value,
            },
        )?;
        Ok(descriptor)
    }

    pub(crate) fn assign_service(
        &self,
        access: &Admission,
        block: BlockId,
        session: Option<SessionId>,
    ) -> Result<BlockDescriptor> {
        let committed = self.transact(|edit, _| {
            let state = edit.state();
            state.check_session(session)?;
            let service = state.service(access, block)?;
            let result = service.value.view(block, session).into();
            if service.scope.id() == session {
                return Ok(result);
            }
            edit.assign_service(block, session);
            Ok(result)
        })?;
        Ok(committed.value)
    }
}

impl Server {
    pub(crate) fn block_method(
        &self,
        access: &Admission,
        stream: &mut Stream,
        block: BlockId,
        request: BlockMethod,
    ) -> Result<()> {
        let state = self.sessions.read();
        if matches!(request, BlockMethod::Metadata) {
            let pane = state
                .blocks
                .listed_terminal(block)
                .ok_or(Error::Missing("terminal"))?;
            let address = pane.binding.process;
            let terminal = Arc::clone(&pane.value);
            drop(state);
            if terminal.sample() {
                self.activity_change.notify();
            }
            let (_, metadata) = terminal.presentation(address, self.name.as_deref());
            return connection::json(stream, b'm', metadata);
        }
        let endpoint = Arc::clone(state.service(access, block)?.value.endpoint());
        drop(state);
        let reply = endpoint.method(request, stream, &self.stopping)?;
        connection::json(stream, b'm', &reply)?;
        if let ServiceReply::External(reply) = reply
            && !reply.events.is_empty()
        {
            self.sessions
                .publish_provider_events(access, block, &endpoint, reply);
        }
        Ok(())
    }

    pub(crate) fn block_stream(
        &self,
        access: &Admission,
        stream: &mut Stream,
        block: BlockId,
        request: BlockStream,
    ) -> Result<()> {
        let state = self.sessions.read();
        if matches!(request, BlockStream::Screen) {
            let terminal = state
                .blocks
                .listed_terminal(block)
                .ok_or(Error::Missing("terminal"))?
                .binding
                .process;
            drop(state);
            self.reply_capture(stream, terminal, CaptureFormat::Text, CaptureRange::Screen)?;
            return Ok(frame::write_frame(stream, b'x', &[])?);
        }
        let endpoint = Arc::clone(state.service(access, block)?.value.endpoint());
        drop(state);
        endpoint.stream(request, stream)
    }
}

#[test]
fn an_opening_service_reserves_its_session_id_until_acquisition_finishes() -> anyhow::Result<()> {
    use crate::blocks::ProviderRegistry;
    use crate::session::close_replay::CloseAttempt;
    use crate::session::undo::UndoOwner;
    use kade_config::Config;
    use kade_protocol::CloseId;
    use kade_protocol::api::session::{CloseTarget, SessionClose, SessionCloseGuard, UndoSelector};
    use std::thread;
    use std::time::Duration;

    let root = tempfile::tempdir()?;
    let server = Server::new(
        root.path().join("host"),
        Config::default(),
        None,
        ProviderRegistry::default(),
        Arc::default(),
    );
    let sessions = &server.sessions;
    let owner = SessionId(fresh_id());
    let request_id = RequestId(fresh_id());
    let request = |session| CreateService {
        request_id,
        session,
        provider: ServiceSpec::DialTunnel {
            port: NonZeroU16::MIN,
        },
    };
    let access = Admission::Local;
    let create = |session| {
        sessions.create_service(&access, request(session), |caller, spec| {
            server.providers.acquire(caller, spec)
        })
    };
    let undo = UndoOwner {
        caller: access.caller(),
        client: None,
    };
    sessions.create_session(access.caller(), owner, None, Vec::new())?;

    let (entered, starting) = flume::bounded(1);
    let (release, resume) = flume::bounded(1);
    let timeout = Duration::from_secs(5);
    thread::scope(|scope| {
        let acquiring = scope.spawn(|| {
            sessions.create_service(&access, request(Some(owner)), |caller, spec| {
                let service = server.providers.acquire(caller, spec)?;
                entered.send(()).unwrap();
                resume.recv_timeout(timeout).unwrap();
                Ok(service)
            })
        });
        starting.recv_timeout(timeout).unwrap();

        assert_eq!(sessions.status(&access).services, 0);
        assert!(matches!(
            sessions.delete_session(owner),
            Err(Error::Conflict(_))
        ));
        assert!(matches!(create(Some(owner)), Err(Error::Conflict(_))));
        let selection = SessionClose {
            id: owner,
            close: CloseId(fresh_id()),
            at: sessions.status(&access).version,
        };
        sessions
            .close_selection(CloseAttempt::session(
                undo,
                selection,
                SessionCloseGuard::Membership,
            ))
            .unwrap();
        let closed = sessions.status(&access);
        release.send(()).unwrap();
        assert!(matches!(
            acquiring.join().unwrap(),
            Err(Error::RestoreSession(_))
        ));
        assert_eq!(sessions.status(&access), closed);
    });

    let target = sessions.resolve_undo(undo, UndoSelector::Latest)?;
    sessions.undo_close(undo, CloseTarget::Resolved(target))?;
    sessions.delete_session(owner)?;
    let opened = create(None)?;
    assert_eq!(create(None)?, opened);
    assert_eq!(sessions.status(&access).services, 1);
    sessions.shutdown(false);
    Ok(())
}
