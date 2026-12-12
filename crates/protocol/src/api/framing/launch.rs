//! Open a terminal in a host tab. Resolve an uncertain reply without issuing a second launch.

use crate::api::block::PaneTarget;
use crate::api::catalog::PlacementReceipt;
use crate::api::discovery;
use crate::api::discovery::WORKSPACE_PROTOCOL;
use crate::api::error::{Result, WorkspaceError};
use crate::terminal::{self, Geometry, GridSize, Position};
use crate::{ErrorCode, Rejection, RequestId, WindowId, frame};
use kade_session::BootId;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::{self, Read, Write};

/// A launch request and its success header.
pub const LAUNCH_ATTACH: u8 = b'@';
const REJECTED: u8 = b'-';

/// Client intent tied to the host that owns the visible layout.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    protocol: u16,
    epoch: BootId,
    #[serde(rename = "request_id")]
    id: RequestId,
    action: Action,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Create {
        target: PaneTarget,
        cwd: Option<String>,
        grid: [u8; 8],
    },
    Resolve {
        tab: WindowId,
        pane: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    request_id: RequestId,
    placement: PlacementReceipt,
}

/// The confirmed placement and first cursor of the attached terminal.
pub struct Receipt {
    /// The same placement record returned by a workspace launch.
    pub placement: PlacementReceipt,
    /// The start of the first replay or snapshot.
    pub position: Position,
}

impl Action {
    fn destination(&self) -> (WindowId, Cow<'_, str>) {
        match self {
            Self::Resolve { tab, pane } => (*tab, Cow::Borrowed(pane)),
            Self::Create { target, .. } => match target {
                PaneTarget::NewWindow { id, .. } => (*id, Cow::Owned(format!("shell-{id}"))),
                PaneTarget::Split(split) => (split.id, Cow::Borrowed(&split.pane)),
            },
        }
    }
}

impl Request {
    /// Use a fresh random request ID for each launch. It is separate from the public resource name.
    #[must_use]
    pub fn new(
        epoch: BootId,
        request_id: RequestId,
        target: PaneTarget,
        cwd: Option<String>,
        grid: Geometry,
    ) -> Self {
        Self {
            protocol: WORKSPACE_PROTOCOL,
            epoch,
            id: request_id,
            action: Action::Create {
                target,
                cwd,
                grid: GridSize::encode(grid),
            },
        }
    }

    /// The expected host run. A transport cache cannot override this value.
    #[must_use]
    pub const fn epoch(&self) -> BootId {
        self.epoch
    }

    /// Look up the original live process. This request contains no launch instructions.
    #[must_use]
    pub fn resolve(&self) -> Self {
        let (tab, pane) = self.action.destination();
        Self {
            protocol: self.protocol,
            epoch: self.epoch,
            id: self.id,
            action: Action::Resolve {
                tab,
                pane: pane.into_owned(),
            },
        }
    }

    /// A lookup may rediscover a changed transport, but can never launch a shell.
    #[must_use]
    pub const fn is_resolution(&self) -> bool {
        matches!(self.action, Action::Resolve { .. })
    }

    /// Encode the complete first frame before any transport write.
    ///
    /// # Errors
    /// Reject an oversized request.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        frame::write_frame(&mut bytes, LAUNCH_ATTACH, &serde_json::to_vec(self)?)?;
        Ok(bytes)
    }

    /// Verify both the workspace result and the terminal stream before releasing pending input.
    ///
    /// # Errors
    /// Return [`WorkspaceError::LaunchRejected`] for an explicit refusal. Any other failure can follow a commit.
    pub fn receive(&self, reader: &mut dyn Read) -> Result<Receipt> {
        let (op, data) = frame::read_frame(reader)?;
        if op == REJECTED {
            return Err(WorkspaceError::LaunchRejected(Rejection::decode(&data)?));
        }
        if op != LAUNCH_ATTACH {
            return Err(WorkspaceError::Confirmation);
        }
        let Confirmation {
            request_id,
            placement,
        } = serde_json::from_slice(&frame::read_message(reader, data)?)?;
        if request_id != self.id || placement.version.epoch != self.epoch {
            return Err(WorkspaceError::Confirmation);
        }
        placement.validate()?;
        let (id, pane) = self.action.destination();
        if placement.destination.id != id || placement.terminal.name != pane {
            return Err(WorkspaceError::Confirmation);
        }

        let (op, data) = frame::read_frame(reader)?;
        if op != terminal::CURSOR {
            return Err(WorkspaceError::Confirmation);
        }
        Ok(Receipt {
            placement,
            position: Position::decode(&data)?,
        })
    }
}

/// A host-validated destination. Only a create operation has launch parameters.
pub struct Checked {
    /// Client-generated identity of the original launch.
    pub request_id: RequestId,
    /// Expected tab.
    pub tab: WindowId,
    /// Expected terminal resource.
    pub pane: String,
    /// Absent on a lookup. The host must never create a missing process for a lookup.
    pub create: Option<Create>,
}

/// A new interactive shell. The CLI's program and environment overrides remain separate.
pub struct Create {
    /// Placement in a host tab.
    pub target: PaneTarget,
    /// Requested working directory, or the normal launch default.
    pub cwd: Option<String>,
    /// Validated initial PTY size.
    pub grid: Geometry,
}

/// Check the complete request before the host changes the workspace.
///
/// # Errors
/// Reject a different protocol, a changed host and malformed targets.
pub fn decode(bytes: &[u8], epoch: BootId) -> Result<Checked> {
    let request: Request = discovery::decode(bytes)?;
    if request.epoch != epoch {
        return Err(WorkspaceError::Restarted);
    }
    let (tab, pane) = request.action.destination();
    if !terminal::valid_name(&pane) {
        return Err(WorkspaceError::Invalid("terminal name"));
    }
    let pane = pane.into_owned();

    let create = match request.action {
        Action::Create { target, cwd, grid } => {
            let grid = GridSize::decode(&grid).ok_or(terminal::TerminalError::Dimensions)?;
            Some(Create { target, cwd, grid })
        }
        Action::Resolve { .. } => None,
    };

    Ok(Checked {
        request_id: request.id,
        tab,
        pane,
        create,
    })
}

/// Send the receipt before handing the stream to the ordinary attachment writer.
///
/// # Errors
/// Return any serialization or transport error. Never send a rejection after a commit.
pub fn acknowledge(
    stream: &mut dyn Write,
    request_id: RequestId,
    placement: PlacementReceipt,
) -> Result<()> {
    let confirmation = Confirmation {
        request_id,
        placement,
    };
    Ok(frame::write_message(
        stream,
        LAUNCH_ATTACH,
        &serde_json::to_vec(&confirmation)?,
    )?)
}

/// Refuse a request that has made no changes.
///
/// # Errors
/// Return any write error.
pub fn reject(stream: &mut dyn Write, code: ErrorCode, message: &str) -> io::Result<()> {
    frame::write_frame(stream, REJECTED, &code.encode(message))
}

#[cfg(test)]
mod tests;
