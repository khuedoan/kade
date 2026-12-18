//! Service calls can retain an endpoint without keeping the block open.

use super::external::ExternalReply;
use crate::admission::{Admission, Caller};
use crate::{Error, Result};
use kade_protocol::api::block::service::{FilesystemList, FilesystemStat, TunnelEndpoint};
use kade_protocol::api::block::{BlockMethod, BlockStream, ServiceSpec, ServiceView};
use kade_session::{BlockId, SessionId};
use kade_transport::local::UnixStream as Stream;
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[derive(Clone)]
pub(crate) struct Service {
    pub(super) creator: Caller,
    pub(super) spec: ServiceSpec,
    endpoint: Arc<Endpoint>,
    _lifetime: flume::Sender<()>,
}

impl Service {
    pub(super) fn new(
        creator: Caller,
        spec: ServiceSpec,
        provider: impl Provider + 'static,
    ) -> Self {
        let (lifetime, closed) = flume::bounded(0);
        Self {
            creator,
            spec,
            endpoint: Arc::new(Endpoint {
                provider: Box::new(provider),
                closed,
            }),
            _lifetime: lifetime,
        }
    }

    pub(crate) const fn endpoint(&self) -> &Arc<Endpoint> {
        &self.endpoint
    }

    pub(crate) fn visible_to(&self, access: &Admission) -> bool {
        matches!(access, Admission::Local)
            || access.caller() == self.creator && access.allows(&self.spec)
    }

    pub(crate) fn view(&self, block_id: BlockId, session: Option<SessionId>) -> ServiceView {
        ServiceView {
            block_id,
            session,
            provider: self.spec.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum ServiceReply {
    Stat(FilesystemStat),
    List(FilesystemList),
    Endpoint(TunnelEndpoint),
    External(ExternalReply),
}

pub(super) struct CallContext<'a> {
    pub(super) client: &'a Stream,
    pub(super) stopping: &'a AtomicBool,
    pub(super) closed: &'a flume::Receiver<()>,
}

pub(super) trait Provider: Send + Sync {
    fn call(&self, method: BlockMethod, context: &CallContext<'_>) -> Result<ServiceReply>;

    fn open(
        &self,
        _request: BlockStream,
        _stream: &mut Stream,
        _closed: &flume::Receiver<()>,
    ) -> Result<()> {
        Err(Error::Invalid("stream for provider"))
    }
}

pub(crate) struct Endpoint {
    provider: Box<dyn Provider>,
    closed: flume::Receiver<()>,
}

impl Endpoint {
    pub(crate) fn method(
        &self,
        request: BlockMethod,
        client: &Stream,
        stopping: &AtomicBool,
    ) -> Result<ServiceReply> {
        let context = CallContext {
            client,
            stopping,
            closed: &self.closed,
        };
        if context.closed.is_disconnected() {
            return Err(Error::Missing("service block"));
        }
        self.provider.call(request, &context)
    }

    pub(crate) fn stream(&self, request: BlockStream, stream: &mut Stream) -> Result<()> {
        if self.closed.is_disconnected() {
            return Err(Error::Missing("service block"));
        }
        self.provider.open(request, stream, &self.closed)
    }
}
