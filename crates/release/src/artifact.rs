use crate::Target;
use std::fs::File;
use std::path::Path;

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

    /// Extract a signed desktop archive into a new private directory.
    ///
    /// # Errors
    ///
    /// Returns an error for a non-desktop artifact or an unsafe or invalid archive.
    pub fn extract(self, output: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(self.target.is_desktop(), "Expected a desktop artifact");
        tree::extract(self.file, output)
    }
}

mod tree;

pub(super) use tree::{pack, retain_pair, tree_digest, validate_pair};
