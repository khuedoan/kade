//! Finite replies from the built-in service providers.

use serde::{Deserialize, Serialize};
use std::num::NonZeroU16;

/// Metadata for one path below a filesystem root.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FilesystemStat {
    /// The path is a directory.
    pub directory: bool,
    /// The path is a regular file.
    pub file: bool,
    /// The metadata size in bytes.
    pub size: u64,
}

/// A bounded list of names below a filesystem root.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FilesystemList {
    /// Sorted entry names.
    pub names: Vec<String>,
    /// More entries remain in the directory.
    pub truncated: bool,
}

/// A tunnel's assigned loopback port.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TunnelEndpoint {
    /// The tunnel's local port.
    pub port: NonZeroU16,
}
