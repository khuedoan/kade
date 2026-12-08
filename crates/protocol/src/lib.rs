//! Wire formats and validation rules for the desktop, host and peer.

#![forbid(unsafe_code)]

pub mod frame;

pub use kade_session::{
    BlockId, BootId, ClientId, CloseId, ProcessId, ProcessRef, RegistrationId, RequestId,
    SessionId, WindowId, names,
};
