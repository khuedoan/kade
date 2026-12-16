use kade_protocol::connection::{Connection, Endpoint, Lease};
use std::mem;

#[derive(Debug)]
enum Phase<T> {
    Offline,
    Connecting(Lease),
    Ready(Lease, T),
}

/// One link per server. Only the current connection can publish or use its bootstrap.
#[derive(Debug)]
pub struct Link<T> {
    endpoint: Endpoint,
    phase: Phase<T>,
}

impl<T> Default for Link<T> {
    fn default() -> Self {
        Self {
            endpoint: Endpoint::default(),
            phase: Phase::Offline,
        }
    }
}

impl<T> Link<T> {
    /// Give a transport the endpoint for this link.
    #[must_use]
    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    /// Retire the previous attempt and start a new one.
    #[must_use]
    pub fn connect(&mut self) -> Connection {
        let lease = self.endpoint.connect();
        let connection = lease.connection();
        self.begin(lease);
        connection
    }

    /// Start a local attempt and return any state it retires.
    pub fn begin(&mut self, lease: Lease) -> Option<T> {
        if !self.endpoint.accepts(&lease.connection()) {
            return None;
        }
        self.replace(Phase::Connecting(lease))
    }

    fn replace(&mut self, phase: Phase<T>) -> Option<T> {
        match mem::replace(&mut self.phase, phase) {
            Phase::Ready(_, previous) => Some(previous),
            Phase::Offline | Phase::Connecting(_) => None,
        }
    }

    /// Accept the first bootstrap only from the connecting attempt.
    pub fn bootstrap(&mut self, source: &Connection, value: T) -> bool {
        match mem::replace(&mut self.phase, Phase::Offline) {
            Phase::Connecting(lease) if lease.connection() == *source => {
                self.phase = Phase::Ready(lease, value);
                true
            }
            phase => {
                self.phase = phase;
                false
            }
        }
    }

    /// Retire only the matching attempt and return its last live state.
    pub fn disconnect(&mut self, source: &Connection) -> Option<T> {
        match &self.phase {
            Phase::Connecting(lease) | Phase::Ready(lease, _) if lease.connection() == *source => {
                self.replace(Phase::Offline)
            }
            _ => None,
        }
    }

    pub(crate) const fn current(&self) -> Option<&T> {
        match &self.phase {
            Phase::Ready(_, current) => Some(current),
            Phase::Offline | Phase::Connecting(_) => None,
        }
    }

    pub(crate) const fn connecting(&self) -> bool {
        matches!(self.phase, Phase::Connecting(_))
    }

    pub(crate) fn get_mut(&mut self, source: &Connection) -> Option<&mut T> {
        match &mut self.phase {
            Phase::Ready(lease, value) if lease.connection() == *source => Some(value),
            _ => None,
        }
    }

    /// Read bootstrap state only through its current connection.
    pub fn get(&self, source: &Connection) -> Option<&T> {
        match &self.phase {
            Phase::Ready(lease, value) if lease.connection() == *source => Some(value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Link;

    #[test]
    fn another_endpoint_cannot_replace_a_live_link() {
        let mut link = Link::default();
        let endpoint = link.endpoint();
        let lease = endpoint.connect();
        let current = lease.connection();
        link.begin(lease);
        assert!(link.connecting());
        assert!(link.bootstrap(&current, 1));
        assert!(!link.connecting());
        let other = Link::<()>::default().endpoint().connect();
        let foreign = other.connection();
        assert_eq!(link.begin(other), None);
        assert!(!link.bootstrap(&foreign, 2));
        assert_eq!(link.get(&current), Some(&1));
        let next = link.connect();
        assert!(!endpoint.accepts(&current));
        assert!(endpoint.accepts(&next));
        assert!(link.disconnect(&current).is_none());
        assert!(endpoint.accepts(&next));
        assert!(link.disconnect(&next).is_none());
        assert!(!endpoint.accepts(&next));
        assert!(!link.connecting());
        let live = link.connect();
        assert!(link.bootstrap(&live, 3));
        assert!(!link.bootstrap(&live, 4));
        assert_eq!(link.get(&live), Some(&3));
        assert_eq!(link.disconnect(&live), Some(3));
    }
}
