//! Identify the host process and its wire format before sending a command.

use super::error::{Result, WorkspaceError};
use crate::api::request::ApiRequest;
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Current version of the workspace command and catalog formats.
pub const WORKSPACE_PROTOCOL: u16 = 28;

/// Check the version before decoding any field that can change with it.
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    #[derive(Deserialize)]
    struct Version {
        protocol: u16,
    }

    let Version { protocol } = serde_json::from_slice(bytes)?;
    if protocol != WORKSPACE_PROTOCOL {
        return Err(WorkspaceError::Incompatible(protocol));
    }
    Ok(serde_json::from_slice(bytes)?)
}

/// Wire names of all workspace commands.
pub const WORKSPACE_OPERATIONS: &[&str] = ApiRequest::METHODS;
