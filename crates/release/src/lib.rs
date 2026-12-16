//! Verify release metadata and artifacts with the distributor's pinned key.

mod artifact;
mod feed;
mod identity;

pub use artifact::VerifiedArtifact;
pub use feed::{Feed, Offer, Package};
pub use identity::{Architecture, Channel, Digest, Sequence, Target};
