//! Wire formats and validation rules for the desktop, host and peer.

#![forbid(unsafe_code)]

pub mod frame;
mod rejection;

pub use kade_session::{
    BlockId, BootId, ClientId, CloseId, ProcessId, ProcessRef, RegistrationId, RequestId,
    SessionId, WindowId, names,
};
pub use rejection::{ErrorCode, InvalidRejection, Rejection};
