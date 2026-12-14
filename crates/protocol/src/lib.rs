//! Wire formats and validation rules for the desktop, host and peer.

#![forbid(unsafe_code)]

pub mod api;
pub mod connection;
pub mod filesystem;
pub mod frame;
pub mod pairing;
mod rejection;
pub mod shared;
pub mod terminal;
pub mod tunnel;
pub mod update;

pub use kade_session::{
    BlockId, BootId, ClientId, CloseId, ProcessId, ProcessRef, RegistrationId, RequestId,
    SessionId, WindowId, names,
};
pub use rejection::{ErrorCode, InvalidRejection, Rejection};
