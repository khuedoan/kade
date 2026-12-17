//! Session membership, resource demand, and ordered structural edits.

pub mod demand;
mod edit;
mod engine;
mod snapshot;
pub mod structure;

pub use edit::SessionEdit;
pub(crate) use engine::{
    LiveSession, LiveTerminal, SessionEngines, SessionIndex, SessionMetadata, ViewId, Viewport,
};
pub use snapshot::SessionSnapshot;

#[cfg(test)]
pub(crate) use engine::DisplayMetadata;

pub(crate) use kade_protocol::api::session::SessionScope;
