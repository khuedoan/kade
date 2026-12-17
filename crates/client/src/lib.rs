//! Connect to a host, track its state and send requests.

pub mod api;
pub mod block;
pub mod connection;
pub mod control;
mod error;
pub mod files;
pub mod forwarding;
pub mod handoff;
pub mod host;
pub mod hub;
mod link;
pub mod pairing;
mod pane;
pub mod session;
mod stream;
pub mod terminal;
pub mod update;
pub mod workspace;

pub use error::{Error, Result};
pub use kade_protocol::connection::{Connection, Endpoint, Lease};
pub use link::Link;
pub use pane::{PaneBinding, PaneId, PaneIds};
pub use stream::Stream;

#[cfg(test)]
pub(crate) fn test_pane(number: usize) -> PaneId {
    PaneIds::new().nth(number - 1).unwrap()
}
