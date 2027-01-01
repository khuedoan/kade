use crate::Target;
use std::fs::File;

/// A private file whose size and hash match a signed offer.
pub struct VerifiedArtifact {
    file: File,
    target: Target,
}

impl VerifiedArtifact {
    pub(super) const fn new(file: File, target: Target) -> Self {
        Self { file, target }
    }

    /// Open the verified Linux host artifact for transfer.
    ///
    /// # Errors
    ///
    /// Returns an error if this artifact is for a desktop.
    pub fn into_host(self) -> anyhow::Result<File> {
        anyhow::ensure!(
            matches!(self.target, Target::LinuxHost(_)),
            "Expected a Linux host artifact"
        );
        Ok(self.file)
    }
}

mod tree;

pub(super) use tree::pack;
