//! Stable public identities for remote machines and paired devices.

use crate::{Error, Result};
use kade_transport::iroh::{EndpointId, address};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

/// A canonical public key. An address or invitation cannot be used as a device ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PeerId(Arc<str>);

impl PeerId {
    pub(super) fn new(key: EndpointId) -> Self {
        Self(key.to_string().into())
    }

    pub(super) fn from_address(value: &str) -> Result<Self> {
        Ok(Self(address::public_id(value)?.into()))
    }

    /// The canonical key for presentation and storage.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PeerId {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        Ok(Self::new(text.parse().map_err(address::Error::from)?))
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::{EndpointAddr, SecretKey};

    #[test]
    fn two_routes_identify_the_same_peer_but_neither_is_a_device_key() {
        let key = SecretKey::generate().public();
        let peer = key.to_string().parse::<PeerId>().unwrap();
        for port in [7777, 8888] {
            let addr = EndpointAddr::new(key).with_ip_addr(([127, 0, 0, 1], port).into());
            let route = address::ticket(&addr).unwrap();
            assert_eq!(PeerId::from_address(&route).unwrap(), peer);
            route.parse::<PeerId>().unwrap_err();
            let invitation = address::bootstrap(&addr, Some(&[0; 32])).unwrap();
            invitation.parse::<PeerId>().unwrap_err();
            PeerId::from_address(&invitation).unwrap_err();
        }
        assert_eq!(format!("{peer:.8}"), &peer.as_str()[..8]);
    }
}
