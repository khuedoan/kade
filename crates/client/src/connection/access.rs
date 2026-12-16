//! Connections permitted by the device policy at startup. The transport checks every
//! connection again, so a later restriction still applies.

use super::ConnectHost;
use super::hosts::SavedHost;
use kade_transport::policy::{DevicePolicy, Feature};
use std::sync::Arc;

/// Which remote connections a client can offer.
#[derive(Clone, Default)]
pub struct Access(Option<Arc<DevicePolicy>>);

impl Access {
    /// Read the current device policy. An unreadable policy blocks every remote connection.
    #[must_use]
    pub fn load() -> Self {
        let policy = DevicePolicy::load()
            .inspect_err(|error| tracing::warn!(%error, "Cannot read device policy"));
        Self(policy.ok().map(Arc::new))
    }

    /// Access without administrator restrictions.
    #[must_use]
    pub fn unrestricted() -> Self {
        Self(Some(Arc::default()))
    }

    fn permits(&self, feature: Feature) -> bool {
        self.0
            .as_ref()
            .is_some_and(|policy| policy.permits(feature))
    }

    /// Whether any remote machine can be reached.
    #[must_use]
    pub fn remote(&self) -> bool {
        self.permits(Feature::RemoteAccess)
    }

    /// Whether a new machine can be added.
    #[must_use]
    pub fn pairing(&self) -> bool {
        self.permits(Feature::Pairing)
    }

    /// Whether a saved machine can be opened again.
    #[must_use]
    pub fn saved(&self, host: &SavedHost) -> bool {
        self.remote() && (!host.requires_discovery() || self.permits(Feature::PublicDiscovery))
    }

    /// The restriction that blocks this connection, if any.
    #[must_use]
    pub fn refusal(&self, source: &ConnectHost) -> Option<&'static str> {
        let (invitation, discovery) = match source {
            ConnectHost::Address(target) => (target.is_invitation(), target.requires_discovery()),
            ConnectHost::Saved(host) => (false, host.requires_discovery()),
            ConnectHost::Ssh { .. } => (true, false),
        };
        if !self.remote() {
            Some("Device policy blocks remote access.")
        } else if invitation && !self.pairing() {
            Some("Device policy blocks pairing.")
        } else if discovery && !self.permits(Feature::PublicDiscovery) {
            Some("Public discovery is disabled. Use a private address.")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Access;
    use crate::connection::ConnectHost;
    use crate::pairing::ssh::Diagnostics;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn restrictions_block_only_the_connections_that_need_them() {
        let id = "ae58ff8833241ac82d6ff7611046ed67b5072d142c588d0063e942d9a75502b6";
        let public = ConnectHost::Address(id.parse().unwrap());
        let ssh = ConnectHost::Ssh {
            input: "alice@example.com".into(),
            label: None,
            diagnostics: Diagnostics::Inherit,
        };
        let access = |policy| Access(Some(Arc::new(serde_json::from_value(policy).unwrap())));

        for (access, address, pairing) in [
            (Access::unrestricted(), true, true),
            (access(json!({"allow_pairing": false})), true, false),
            (
                access(json!({"allow_public_discovery": false})),
                false,
                true,
            ),
            (access(json!({"allow_remote_access": false})), false, false),
            (Access(None), false, false),
        ] {
            assert_eq!(access.refusal(&public).is_none(), address);
            assert_eq!(access.refusal(&ssh).is_none(), pairing);
        }
    }
}
