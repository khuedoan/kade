//! Local connection lifetimes. A delayed callback cannot keep a lease alive.
use std::sync::{Arc, Weak};

/// Identity shared by one server link and its transport.
#[derive(Clone, Debug, Default)]
pub struct Endpoint(Arc<()>);

/// A callback token for one attempt at one endpoint.
#[derive(Clone, Debug)]
pub struct Connection {
    endpoint: Endpoint,
    id: Weak<()>,
}

impl PartialEq for Connection {
    fn eq(&self, other: &Self) -> bool {
        self.id.ptr_eq(&other.id)
    }
}

impl Eq for Connection {}

/// The sole owner of a connection. Dropping it retires all callback tokens.
#[derive(Debug)]
pub struct Lease {
    endpoint: Endpoint,
    id: Arc<()>,
}

impl Endpoint {
    /// Start a distinct attempt without reusing an earlier callback token.
    #[must_use]
    pub fn connect(&self) -> Lease {
        Lease {
            endpoint: self.clone(),
            id: Arc::new(()),
        }
    }

    /// Only a live attempt at this endpoint can deliver callbacks.
    #[must_use]
    pub fn accepts(&self, source: &Connection) -> bool {
        Arc::ptr_eq(&self.0, &source.endpoint.0) && source.id.strong_count() != 0
    }
}

impl Lease {
    /// Give the transport a token that cannot extend this lease.
    #[must_use]
    pub fn connection(&self) -> Connection {
        Connection {
            endpoint: self.endpoint.clone(),
            id: Arc::downgrade(&self.id),
        }
    }
}
