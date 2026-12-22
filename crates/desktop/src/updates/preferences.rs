//! Persist only the channel and the periodic check preference.

use super::Channel;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Preferences {
    pub(super) channel: Channel,
    pub(super) daily: bool,
}

impl Preferences {
    pub(super) fn read(directory: &Path) -> Result<Self> {
        let bytes = kade_paths::read_private(&directory.join("preferences.json"), 4096)?;
        bytes.map_or_else(
            || Ok(Self::default()),
            |data| Ok(serde_json::from_slice(&data)?),
        )
    }

    pub(super) fn save(self, directory: &Path) -> Result<()> {
        kade_paths::private_directory(directory)?;
        kade_paths::replace_private(&directory.join("preferences.json"), |file| {
            serde_json::to_writer(file, &self).map_err(io::Error::other)
        })?;
        Ok(())
    }
}
