//! Replies and lifetime shared by both ends of a pairing request.

use std::time::Duration;

/// Time for which a single-use invitation is valid.
pub const LIFETIME: Duration = Duration::from_secs(300);
/// The owner must compare the code before accepting the request.
pub const PENDING: u8 = 3;
/// Return the nonce to confirm that the requesting device is still connected.
pub const CHALLENGE: u8 = 4;
/// The publisher saved this device.
pub const ACCEPTED: u8 = 0;
/// The invitation did not grant access.
pub const DENIED: u8 = 1;
