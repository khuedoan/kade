//! Authorize host commands and direct them to the window that owns the subscription.

mod open;

use kade_client::control::{Delivery, Registration, Request};

pub(crate) struct Control {
    tx: async_channel::Sender<Delivery>,
    registration: Option<Registration>,
    /// This view answers for its host. Other views of the same host stay quiet.
    owns_host_events: bool,
}
