//! Identity and service grants supplied by the local listener or the publisher.

use kade_protocol::api::block::ServiceSpec;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::num::NonZeroU16;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Caller {
    Local,
    Device([u8; 32]),
}

/// The local publisher supplies these grants before relaying any client bytes.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublishedPeer {
    pub(crate) id: [u8; 32],
    pub(crate) forward: HashSet<NonZeroU16>,
    pub(crate) reverse: HashSet<NonZeroU16>,
}

pub(crate) enum Admission {
    Local,
    Device(PublishedPeer),
}

impl Admission {
    pub(crate) const fn caller(&self) -> Caller {
        match self {
            Self::Local => Caller::Local,
            Self::Device(peer) => Caller::Device(peer.id),
        }
    }

    pub(crate) fn allows(
        &self,
        provider: &ServiceSpec<impl Copy + Into<Option<NonZeroU16>>>,
    ) -> bool {
        let Self::Device(peer) = self else {
            return true;
        };
        match provider {
            ServiceSpec::Filesystem { .. } => true,
            ServiceSpec::External { .. } => false,
            ServiceSpec::DialTunnel { port } => peer.forward.contains(port),
            ServiceSpec::ListenTunnel { port } => (*port)
                .into()
                .is_some_and(|port| peer.reverse.contains(&port)),
        }
    }
}
