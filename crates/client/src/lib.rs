//! Connect to a host, track its state and send requests.

mod link;
mod pane;
mod stream;

pub use kade_protocol::connection::{Connection, Endpoint, Lease};
pub use link::Link;
pub use pane::{PaneBinding, PaneId, PaneIds};
pub use stream::Stream;
