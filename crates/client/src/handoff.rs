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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::HostSnapshot;
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
    use serde_json::json;
    use std::sync::Arc;

    const TARGET: &str = concat!(
        "1:5866666666666666666666666666666666666666666666666666666666666666:",
        "00000000000000000000000000000001:",
        "00000000000000000000000000000002:",
        "00000000000000000000000000000003"
    );

    #[test]
    fn pane_handoff_accepts_only_the_canonical_reference() {
        let target: PaneHandoff = TARGET.parse().unwrap();
        assert_eq!(target.to_string(), TARGET);
        assert_eq!(&TARGET[2..66], target.peer().as_str());

        for invalid in [
            TARGET.replacen("1:", "2:", 1),
            format!("{}A", &TARGET[..TARGET.len() - 1]),
            TARGET.replacen("01:", "00:", 1),
            TARGET.replacen("02:", "00:", 1),
            TARGET.replacen("03", "00", 1),
            format!("{TARGET}:new tab"),
            format!(" {TARGET}"),
            TARGET.replacen(':', "/", 1),
        ] {
            assert_eq!(
                invalid.parse::<PaneHandoff>(),
                Err(InvalidHandoff),
                "{invalid}"
            );
        }
    }

    #[test]
    fn pane_handoff_checks_the_peer_and_exact_live_process() {
        let target: PaneHandoff = TARGET.parse().unwrap();
        let process = target.process;
        let host = HandoffHost(target.peer());
        let other = "14361b133182ce7aa97ddf22370a7fe436446e30323f3ec0c7a2ea4cd95c58da"
            .parse()
            .unwrap();
        let snapshot = |process: ProcessRef| {
            Arc::new(HostSnapshot::from(
                serde_json::from_value::<WorkspaceSnapshot>(json!({
                    "protocol": WORKSPACE_PROTOCOL,
                    "epoch": process.boot,
                    "revision": 1,
                    "host_build": {"version": "test"},
                    "split_policy": "auto_balance",
                    "undo_seconds": 60,
                    "terminals": [{
                        "name": "shell",
                        "block_id": process.block,
                        "process_id": process.process
                    }],
                    "sessions": [],
                    "windows": [{
                        "id": "00000000000000000000000000000004",
                        "is_active": true,
                        "focused_block_id": process.block,
                        "layout": {
                            "name": "Shell",
                            "blocks": [process.block],
                            "tree": {"k": "p", "i": 0}
                        }
                    }]
                }))
                .unwrap(),
            ))
        };
        let mut workspace = Workspace::default();
        assert_eq!(target.resolve(host, &workspace), None);

        workspace.update(&snapshot(process)).unwrap();
        assert_eq!(target.resolve(host, &workspace), Some(process));
        assert_eq!(target.resolve(HandoffHost(&other), &workspace), None);
        assert_eq!(
            PaneHandoff::current(host, &workspace, process).as_ref(),
            Some(&target)
        );

        workspace.disconnect();
        assert_eq!(target.resolve(host, &workspace), None);
        assert!(PaneHandoff::current(host, &workspace, process).is_none());

        for replacement in [
            ProcessRef {
                process: "00000000000000000000000000000004".parse().unwrap(),
                ..process
            },
            ProcessRef {
                boot: "00000000000000000000000000000004".parse().unwrap(),
                ..process
            },
        ] {
            let mut workspace = Workspace::default();
            workspace.update(&snapshot(replacement)).unwrap();
            assert_eq!(target.resolve(host, &workspace), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pane_handoff_scopes_the_local_public_id_to_its_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().canonicalize().unwrap();
        let default = Host::local(path.clone(), || unreachable!());
        let wrong_socket = Host::socket(path.join("other.sock")).unwrap();
        let other = tempfile::tempdir().unwrap();
        let wrong_workspace = Host::directory(other.path()).unwrap();
        let target: PaneHandoff = TARGET.parse().unwrap();

        assert!(HandoffHost::remote(&default).is_none());
        assert!(LocalPublisher::probe(&path).is_none());

        let publisher = LocalPublisher {
            workspace: path,
            peer: target.peer().clone(),
        };
        assert!(target.matches_host(publisher.host(&default).unwrap()));
        assert!(publisher.host(&wrong_socket).is_none());
        assert!(publisher.host(&wrong_workspace).is_none());
    }
}
