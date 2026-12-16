use crate::lua::{self, Result};
use kade_protocol::api::session::MAX_HOSTED_SESSIONS;
use kade_protocol::api::window::{MAX_HOSTED_TERMINALS, MAX_HOSTED_WINDOWS};
use mlua::Value;
use serde::Serialize;

/// A workspace policy limit. Zero permits the full capacity of the workspace format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct WorkspaceLimit<const MAX: usize, const DEFAULT: usize>(usize);

impl<const MAX: usize, const DEFAULT: usize> WorkspaceLimit<MAX, DEFAULT> {
    /// Return a policy for a valid configured count.
    #[must_use]
    pub const fn new(configured: usize) -> Option<Self> {
        if configured <= MAX {
            Some(Self(configured))
        } else {
            None
        }
    }

    /// Report whether a policy cap applies.
    #[must_use]
    pub const fn is_limited(self) -> bool {
        self.0 != 0
    }

    /// Check whether a batch fits in the remaining capacity.
    #[must_use]
    pub const fn allows(self, occupied: usize, added: usize) -> bool {
        let limit = if self.is_limited() { self.0 } else { MAX };
        added <= limit.saturating_sub(occupied)
    }

    pub(super) fn parse(value: &Value) -> Result<Self> {
        lua::integer(value, 0, MAX).map(Self)
    }
}

impl<const MAX: usize, const DEFAULT: usize> Default for WorkspaceLimit<MAX, DEFAULT> {
    fn default() -> Self {
        const {
            assert!(
                DEFAULT <= MAX,
                "default workspace limit exceeds the hard bound"
            );
        };
        Self(DEFAULT)
    }
}

/// Maximum named sessions, including sessions held for Undo.
pub type SessionLimit = WorkspaceLimit<MAX_HOSTED_SESSIONS, 64>;

/// Optional host-wide tab cap, including tabs held for Undo.
pub type HostTabLimit = WorkspaceLimit<MAX_HOSTED_WINDOWS, 0>;

/// Maximum open tabs in a named session or the ungrouped workspace.
pub type SessionTabLimit = WorkspaceLimit<MAX_HOSTED_WINDOWS, 64>;

/// Maximum terminals on the host, including detached terminals and those held for Undo.
pub type TerminalLimit = WorkspaceLimit<MAX_HOSTED_TERMINALS, 256>;
