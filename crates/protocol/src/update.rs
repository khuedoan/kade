//! Management messages for the local server.

use crate::api::server::HostBuild;
use kade_session::BootId;
use serde::{Deserialize, Serialize};

/// Private management socket, never forwarded to peers.
pub const SOCKET: &str = "app.sock";

#[derive(Serialize, Deserialize)]
/// A request for the host on the private management socket.
pub enum Request {
    /// Compare the two builds.
    Check {
        /// Desktop wire version.
        protocol: u16,
        /// Desktop build identity.
        build: HostBuild,
    },
    /// Save and exit if the same server is still running.
    Confirm {
        /// Boot identity from the restart offer.
        epoch: BootId,
    },
    /// Read this workspace's host configuration again.
    ReloadConfig(ReloadTarget),
    /// Save and stop the workspace selected by the local CLI.
    Stop {
        /// Encoded file name of the workspace socket in this directory.
        socket_name: Vec<u8>,
        /// Refuse to stop while the workspace has work or clients.
        if_idle: bool,
    },
}

/// Identify a local workspace without accepting a configuration path.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReloadTarget {
    /// Workspace protocol of the caller.
    pub protocol: u16,
    /// Encoded file name of the workspace socket in this directory.
    pub socket_name: Vec<u8>,
}

/// Result of a request to reload the host configuration.
#[derive(Serialize, Deserialize)]
pub struct ConfigReload {
    /// Host file reads since startup, including failed reads.
    pub generation: u64,
    /// Whether the host could apply the settings.
    pub outcome: ReloadOutcome,
}

/// The host keeps the previous settings unless it can apply the complete file.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadOutcome {
    /// The host uses the file or the defaults if the file is absent.
    Applied,
    /// The host could not read or validate its configuration.
    Invalid,
    /// A reload, workspace edit or terminal launch is in progress.
    Busy,
}

#[derive(Serialize, Deserialize)]
/// Result of a local management request.
pub enum Reply {
    /// No update needed.
    Current,
    /// The host needs consent before it can stop.
    Busy(Update),
    /// Result of a local configuration reload.
    Config(ConfigReload),
    /// The host saved its state and stopped.
    Stopped,
    /// The host could not complete the request.
    Failed,
}

/// A restart offer for exactly one local server process.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// Server process that issued this offer.
    pub epoch: BootId,
    /// The desktop cannot use the current server protocol.
    pub required: bool,
}

/// Identity of the running Kade build.
#[must_use]
pub fn build() -> HostBuild {
    HostBuild {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        source: option_env!("KADE_HOST_SOURCE")
            .filter(|source| !source.is_empty())
            .map(str::to_owned),
    }
}
