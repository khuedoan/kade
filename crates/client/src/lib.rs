//! Connect to a host, track its state and send requests.

pub mod api;
pub mod block;
mod error;
mod link;
pub mod pairing;
mod pane;
mod stream;

pub use error::{Error, Result};
pub use kade_protocol::connection::{Connection, Endpoint, Lease};
pub use link::Link;
pub use pane::{PaneBinding, PaneId, PaneIds};
pub use stream::Stream;
