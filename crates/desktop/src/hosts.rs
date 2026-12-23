pub(crate) mod preferences;
mod remote;
pub(crate) mod saved;
use gpui::{App, Entity, EntityId, ScrollHandle, WeakEntity, Window, WindowHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct HostViewId(EntityId);

impl HostViewId {
    pub(crate) fn key(self) -> u64 {
        self.0.as_u64()
    }

    #[cfg(test)]
    pub(crate) fn fixture(value: u64) -> Self {
        Self(EntityId::from(value))
    }
}
