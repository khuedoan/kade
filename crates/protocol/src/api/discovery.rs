//! Identify the host process and its wire format before sending a command.

use super::error::{Result, WorkspaceError};
use crate::api::request::ApiRequest;
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Current version of the workspace command and catalog formats.
pub const WORKSPACE_PROTOCOL: u16 = 28;

/// Workspace versions whose formats this client understands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceProtocol {
    /// The limited CLI command and catalog contract for protocol 23.
    V23,
    /// The limited CLI command and catalog contract for protocol 26.
    V26,
    /// Protocol 27 has no shared file panes.
    V27,
    /// The current command and catalog contract.
    Current,
}

impl WorkspaceProtocol {
    /// The number to use in a wire probe.
    #[must_use]
    pub const fn number(self) -> u16 {
        match self {
            Self::V23 => 23,
            Self::V26 => 26,
            Self::V27 => 27,
            Self::Current => WORKSPACE_PROTOCOL,
        }
    }
}

/// Version policy for a workspace exchange.
#[derive(Clone, Copy, Debug, Default)]
pub enum ProtocolPolicy {
    /// Require the current version.
    #[default]
    Exact,
    /// Accept an older version with a defined CLI contract.
    Compatible,
}

/// Check the version before decoding any field that can change with it.
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    Ok(decode_with(bytes, ProtocolPolicy::Exact)?.1)
}

pub(crate) fn decode_with<T: DeserializeOwned>(
    bytes: &[u8],
    policy: ProtocolPolicy,
) -> Result<(WorkspaceProtocol, T)> {
    #[derive(Deserialize)]
    struct Version {
        protocol: u16,
    }

    let Version { protocol } = serde_json::from_slice(bytes)?;
    let version = match (protocol, policy) {
        (WORKSPACE_PROTOCOL, _) => WorkspaceProtocol::Current,
        (23, ProtocolPolicy::Compatible) => WorkspaceProtocol::V23,
        (26, ProtocolPolicy::Compatible) => WorkspaceProtocol::V26,
        (27, ProtocolPolicy::Compatible) => WorkspaceProtocol::V27,
        _ => return Err(WorkspaceError::Incompatible(protocol)),
    };
    Ok((version, serde_json::from_slice(bytes)?))
}

/// Wire names of all workspace commands.
pub const WORKSPACE_OPERATIONS: &[&str] = ApiRequest::METHODS;
