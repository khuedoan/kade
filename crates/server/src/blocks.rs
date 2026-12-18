//! Live service endpoints. Only a service holds the sender that keeps its endpoint open.

mod external;
mod filesystem;
mod provider;
mod registry;
pub(crate) mod terminal;
mod tunnel;

pub(crate) use external::ExternalReply;
pub(crate) use provider::{Endpoint, Service, ServiceReply};
pub(super) use registry::ProviderRegistry;
pub(crate) use tunnel::RestartableTunnel;
