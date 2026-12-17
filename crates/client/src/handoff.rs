//! The public identity of one pane that another Apple client can continue.

use crate::connection::PeerId;
use crate::host::Host;
use crate::workspace::Workspace;
use kade_protocol::ProcessRef;
#[cfg(target_os = "macos")]
use kade_transport::iroh::publisher;
use std::error::Error;
#[cfg(target_os = "macos")]
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::{array, fmt};

/// The public identity of a host that can take part in Handoff.
#[derive(Clone, Copy)]
pub struct HandoffHost<'a>(&'a PeerId);

impl<'a> HandoffHost<'a> {
    /// Use the authenticated remote connection if the grant still permits access.
    #[must_use]
    pub fn remote(host: &'a Host) -> Option<Self> {
        let client = host.remote_client()?;
        (!client.access_denied()).then_some(Self(client.target_id()))
    }
}

/// The public identity reported by a publisher for a local Mac workspace.
#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq)]
pub struct LocalPublisher {
    workspace: PathBuf,
    peer: PeerId,
}

#[cfg(target_os = "macos")]
impl LocalPublisher {
    /// Read the publisher that is already serving the given workspace.
    #[must_use]
    pub fn probe(workspace: &Path) -> Option<Self> {
        let peer = publisher::read_id(workspace)
            .ok()?
            .to_string()
            .parse()
            .ok()?;
        Some(Self {
            workspace: workspace.to_owned(),
            peer,
        })
    }

    /// Use the public ID only with the local socket that the publisher serves.
    #[must_use]
    pub fn host(&self, host: &Host) -> Option<HandoffHost<'_>> {
        (host.workspace_directory() == Some(self.workspace.as_path())
            && host
                .workspace_socket()
                .is_some_and(|socket| socket.ends_with("tty.sock")))
        .then_some(HandoffHost(&self.peer))
    }

    /// The public identity for selecting between the local and remote catalogs.
    #[must_use]
    pub const fn peer(&self) -> &PeerId {
        &self.peer
    }
}

/// A reference to an existing pane. It carries no route or authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneHandoff {
    peer: PeerId,
    process: ProcessRef,
}

impl PaneHandoff {
    /// The activity declared by the Apple app bundles.
    pub const ACTIVITY: &str = "dev.kade.handoff.pane";

    /// The only payload key in the Apple activity.
    pub const KEY: &str = "target";

    const VERSION: &str = "1";
    const PAYLOAD_LEN: usize = {
        const PEER_HEX: usize = 64;
        const ID_HEX: usize = 2 * size_of::<u128>();
        const PROCESS_FIELDS: usize = 3;
        const SEPARATORS: usize = 1 + PROCESS_FIELDS;
        Self::VERSION.len() + SEPARATORS + PEER_HEX + PROCESS_FIELDS * ID_HEX
    };

    /// Create a target from the exact process in the live workspace.
    #[must_use]
    pub fn current(
        host: HandoffHost<'_>,
        workspace: &Workspace,
        process: ProcessRef,
    ) -> Option<Self> {
        let target = Self {
            peer: host.0.clone(),
            process,
        };
        target.resolve(host, workspace)?;
        Some(target)
    }

    /// Public identity to look up in the device's own host list.
    #[must_use]
    pub const fn peer(&self) -> &PeerId {
        &self.peer
    }

    /// Check the public ID before waiting for the selected host's catalog.
    #[must_use]
    pub fn matches_host(&self, host: HandoffHost<'_>) -> bool {
        self.peer() == host.0
    }

    /// Check the selected host and its live catalog before changing the local view.
    #[must_use]
    pub fn resolve(&self, host: HandoffHost<'_>, workspace: &Workspace) -> Option<ProcessRef> {
        self.matches_host(host).then_some(())?;
        workspace.process_name(self.process)?;
        workspace.owner(self.process.block)?;
        Some(self.process)
    }
}

/// The activity payload is invalid or uses a different version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidHandoff;

impl fmt::Display for InvalidHandoff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The pane Handoff is invalid.")
    }
}

impl Error for InvalidHandoff {}

impl fmt::Display for PaneHandoff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}:{}:{}",
            Self::VERSION,
            self.peer,
            self.process.boot,
            self.process.block,
            self.process.process
        )
    }
}

impl FromStr for PaneHandoff {
    type Err = InvalidHandoff;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != Self::PAYLOAD_LEN {
            return Err(InvalidHandoff);
        }

        let mut fields = text.split(':');
        let [
            Some(Self::VERSION),
            Some(peer),
            Some(boot),
            Some(block),
            Some(process),
            None,
        ] = array::from_fn(|_| fields.next())
        else {
            return Err(InvalidHandoff);
        };
        let id: PeerId = peer.parse().map_err(|_| InvalidHandoff)?;
        if id.as_str() != peer {
            return Err(InvalidHandoff);
        }

        Ok(Self {
            peer: id,
            process: ProcessRef {
                boot: boot.parse().map_err(|_| InvalidHandoff)?,
                block: block.parse().map_err(|_| InvalidHandoff)?,
                process: process.parse().map_err(|_| InvalidHandoff)?,
            },
        })
    }
}
