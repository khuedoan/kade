//! A session owns blocks. Placement does not determine resource lifetime.

mod presence;
mod registry;

pub use presence::{CloseGroup, NotListed, Presence};
pub use registry::{
    BlockRegistry, NewTerminal, RegisteredService, RegisteredTerminal, StartConflict,
};
