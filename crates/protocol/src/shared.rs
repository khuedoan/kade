//! Messages for the host directory shared through a peer.

use crate::names::valid_host_name;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Select the shared directory service on a peer stream.
pub const SERVICE: u8 = 13;

/// Maximum number of entries after a batch of edits.
pub const MAX_HOSTS: usize = 128;
/// Limit for a request or response. A full directory can include a route for each host.
pub const MAX_MESSAGE_BYTES: usize = 3 * 1024 * 1024;

/// A host that other clients can discover through this peer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostEntry {
    /// Canonical host public key.
    pub id: String,
    /// Display name chosen by the user.
    pub name: String,
    /// Explicit address for a private route.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

/// A saved host does not match its address or has an invalid display name.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum InvalidHost {
    /// The authenticated address points to a different host.
    #[error("Host ID does not match the address")]
    Id,
    /// Two records in the same directory use the same identity.
    #[error("Duplicate host ID")]
    Duplicate,
    /// The name cannot be displayed in a host list.
    #[error("Invalid host name")]
    Name,
}

impl HostEntry {
    /// Check the name and the identity resolved by the transport.
    ///
    /// # Errors
    /// Reject an invalid name or an address for a different host.
    pub fn validate(&self, public_id: &str) -> Result<(), InvalidHost> {
        if public_id != self.id {
            return Err(InvalidHost::Id);
        }
        if !valid_host_name(&self.name) {
            return Err(InvalidHost::Name);
        }
        Ok(())
    }

    /// Use public discovery only when no explicit address is stored.
    #[must_use]
    pub fn address(&self) -> &str {
        self.route.as_deref().unwrap_or(&self.id)
    }
}

/// One change to the shared directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum HostEdit {
    /// Add or replace an entry.
    Save(HostEntry),
    /// Remove an entry.
    Forget {
        /// Public identity to remove.
        id: String,
    },
}

impl HostEdit {
    /// Get the identity that this edit replaces or removes.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Save(entry) => &entry.id,
            Self::Forget { id } => id,
        }
    }

    /// Remove all entries with the same identity, then append the replacement if present.
    pub fn apply(&self, entries: &mut Vec<HostEntry>) {
        entries.retain(|entry| entry.id != self.id());
        if let Self::Save(entry) = self {
            entries.push(entry.clone());
        }
    }
}

/// One operation on the shared directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// List the saved hosts.
    Hosts,
    /// Apply a batch in order and save the result once.
    EditHosts {
        /// Changes in the order chosen by the client.
        edits: Vec<HostEdit>,
    },
}

/// Result of one shared operation.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "result", content = "value", rename_all = "snake_case")]
pub enum Response {
    /// Current directory entries.
    Hosts(Vec<HostEntry>),
    /// The peer accepted the change.
    Saved,
    /// The operation failed with this message.
    Error(String),
}

#[cfg(test)]
#[test]
fn remote_device_administration_is_not_a_shared_operation() {
    for op in ["devices", "invite", "revoke"] {
        let request = serde_json::json!({"op":op,"id":"device"});
        serde_json::from_value::<Request>(request).unwrap_err();
    }
}

#[test]
fn an_unknown_route_field_must_not_enable_discovery() {
    use serde_json::json;

    let mut save = json!({
        "edit": "save",
        "id": "5866666666666666666666666666666666666666666666666666666666666666",
        "name": "Office",
    });
    let HostEdit::Save(host) = serde_json::from_value(save.clone()).unwrap() else {
        panic!("expected a host entry")
    };
    assert_eq!(host.address(), host.id);
    save["routes"] = json!("direct");
    serde_json::from_value::<HostEdit>(save).unwrap_err();
}
