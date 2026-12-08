use super::TerminalError;
use serde::{Deserialize, Serialize};

/// Change the control request associated with a stable client key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Claim {
    /// Join the queue if another client has control.
    Request,
    /// Take control immediately.
    Take,
    /// Give up control or withdraw a pending request.
    Release,
}

impl Claim {
    /// Read an operation byte and exactly 16 bytes of client identity.
    #[must_use]
    pub fn decode(data: &[u8]) -> Option<(Self, [u8; 16])> {
        let (&op, key) = data.split_first()?;
        Some((Self::action(op)?, key.try_into().ok()?))
    }

    /// Decode the single action byte common to input and size claims.
    #[must_use]
    pub const fn action(op: u8) -> Option<Self> {
        match op {
            0 => Some(Self::Request),
            1 => Some(Self::Take),
            2 => Some(Self::Release),
            _ => None,
        }
    }
}

/// Control state reported to a single attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "snake_case")]
pub enum ControlState {
    /// The viewer has no pending request.
    Watching,
    /// The viewer is in the queue.
    Waiting,
    /// The viewer can send input to the program.
    Controlling,
}

impl ControlState {
    /// Read the control state from its wire value.
    ///
    /// # Errors
    /// Returns an error for an unknown state.
    pub const fn decode(state: u8) -> Result<Self, TerminalError> {
        match state {
            0 => Ok(Self::Watching),
            1 => Ok(Self::Waiting),
            2 => Ok(Self::Controlling),
            _ => Err(TerminalError::Control),
        }
    }
}

/// How the current attachment obtained control of the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneController {
    /// The host assigned control by focus.
    Automatic {
        /// ID of the focused viewer.
        attachment: u64,
    },
    /// The host granted an explicit claim.
    Explicit {
        /// ID of the viewer that holds the claim.
        attachment: u64,
    },
}

impl PaneController {
    /// Get the attachment ID, independent of how it received control.
    #[must_use]
    pub const fn attachment(self) -> u64 {
        match self {
            Self::Automatic { attachment } | Self::Explicit { attachment } => attachment,
        }
    }
}

/// The current owner and connected waiters as seen by the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneControlStatus {
    /// Active attachment, if any.
    pub controller: Option<PaneController>,
    /// Connected attachment IDs in queue order.
    pub waiting: Vec<u64>,
}
