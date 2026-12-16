use kade_protocol::ProcessRef;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::iter::FusedIterator;
use std::num::NonZeroU64;

/// Identity of a pane in a local workspace, independent of its position or process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(transparent)]
#[repr(transparent)]
pub struct PaneId(NonZeroU64);

impl PaneId {
    /// Return the number for interfaces that require an integer key.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// One local pane attached to an exact process on a host run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneBinding {
    /// Viewer identity within the local workspace.
    pub pane: PaneId,
    /// Host run, block and running process attached to the viewer.
    pub process: ProcessRef,
}

/// Issues fresh IDs within one workspace's local identity scope.
pub struct PaneIds {
    next: Option<NonZeroU64>,
}

impl PaneIds {
    /// Start a new local identity scope.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next: Some(NonZeroU64::MIN),
        }
    }
}

impl Default for PaneIds {
    fn default() -> Self {
        Self::new()
    }
}

impl Iterator for PaneIds {
    type Item = PaneId;

    fn next(&mut self) -> Option<PaneId> {
        let id = self.next?;
        self.next = id.checked_add(1);
        Some(PaneId(id))
    }
}

impl FusedIterator for PaneIds {}

#[cfg(test)]
mod tests {
    use super::{NonZeroU64, PaneIds};

    #[test]
    fn allocation_stops_instead_of_reusing_a_pane_id() {
        let mut ids = PaneIds {
            next: NonZeroU64::new(u64::MAX - 1),
        };

        assert_eq!(ids.next().map(super::PaneId::get), Some(u64::MAX - 1));
        assert_eq!(ids.next().map(super::PaneId::get), Some(u64::MAX));
        assert_eq!(ids.next(), None);
        assert_eq!(ids.next(), None);
    }
}
