//! Run a shared workspace and its persistent terminal processes.

mod activity;
mod admission;
mod attachment;
mod blocks;
mod clients;
mod connection;
mod dispatch;
mod error;
mod events;
mod file_watch;
mod lifecycle;
mod persistence;
mod platform;
mod ports;
mod program_status;
pub mod programs;
pub mod publisher;
mod session;
mod shell;
pub mod terminfo;

pub use clients::ClientError;
use data_encoding::{BASE64, BASE64_NOPAD, DecodeError};
pub use error::Error;
use error::Result;
use kade_session::BootId;
pub use lifecycle::{ServiceEvent, serve, serve_managed};
use session::Sessions;
use std::num::NonZeroU128;
use std::path::PathBuf;
use std::result;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use uuid::Uuid;

/// What to create when no workspace was saved.
#[derive(Clone, Copy)]
pub enum StartMode {
    /// One terminal without a session.
    Bare,
    /// One terminal in a new session.
    Session,
    /// A named session with local update control for the desktop that starts it.
    Desktop,
}

struct Server {
    file_watches: file_watch::Watches,
    request_log: dispatch::RequestLog,
    clients: clients::Clients,
    events: Arc<events::Events>,

    sessions: Arc<Sessions>,
    providers: blocks::ProviderRegistry,
    activity_change: Arc<activity::ActivityChange>,

    epoch: BootId,
    name: Option<String>,

    socket: PathBuf,
    stopping: Arc<AtomicBool>,
}

fn fresh_id() -> NonZeroU128 {
    NonZeroU128::new(Uuid::new_v4().as_u128()).expect("UUID v4 includes version bits")
}

fn decode_base64(encoded: &[u8]) -> result::Result<Vec<u8>, DecodeError> {
    let decoder = if encoded.ends_with(b"=") {
        BASE64
    } else {
        BASE64_NOPAD
    };
    decoder.decode(encoded)
}
