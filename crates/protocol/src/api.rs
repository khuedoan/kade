//! Host and desktop requests, resources and live subscriptions.

pub mod activity;
pub mod block;
pub mod catalog;
pub mod client;
pub mod discovery;
pub mod error;
pub mod event;
pub mod framing;
pub mod request;
#[cfg(feature = "schema")]
mod schema;
pub mod server;
pub mod session;
pub mod validation;
pub mod window;

#[cfg(test)]
mod tests;
