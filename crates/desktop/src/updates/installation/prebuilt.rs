//! Verify installed and downloaded desktop pairs against signed release records.

use super::{Active, Change, ChannelRelease, Installation, Layout, Target};
use anyhow::{Context as _, Result, ensure};
use kade_release::{Channel, Feed, Offer, Target as ReleaseTarget};
use std::path::Path;

const PROOF: &str = "prebuilt.json";

impl Layout {
    pub(super) fn prebuilt() -> Result<Self> {
        match ReleaseTarget::desktop()? {
            ReleaseTarget::MacDesktop(_) => Ok(Self::Bundle),
            ReleaseTarget::LinuxDesktop(_) => Ok(Self::Portable),
            ReleaseTarget::LinuxHost(_) => anyhow::bail!("Expected a desktop release target"),
        }
    }
}

impl Installation {
    pub(super) fn prebuilt_offer(
        &self,
        feed: &Feed,
        channel: Channel,
        active: &Active,
    ) -> Result<ChannelRelease> {
        let Some(offer) = feed.check(channel, ReleaseTarget::desktop()?)? else {
            return Ok(ChannelRelease::Empty);
        };
        let installed = active
            .release
            .sequence()
            .context("Read the installed release number")?;
        if offer.sequence() == installed {
            if let Some(signed) = active.release.signed() {
                ensure!(
                    offer.digest() == signed.digest(),
                    "The feed changed the artifact for the installed release number"
                );
            }
            return Ok(ChannelRelease::Current);
        }

        let previous_path = active.previous()?;
        let previous = previous_path
            .map(|path| self.signed_record(feed, &path))
            .transpose()?;
        if offer.sequence() < installed {
            return Ok(ChannelRelease::Older);
        }
        if let Some(previous) = previous {
            if offer.sequence() < previous.sequence() {
                return Ok(ChannelRelease::Older);
            }
            if offer.sequence() == previous.sequence() {
                ensure!(
                    offer.digest() == previous.digest(),
                    "The feed changed the artifact for the saved release number"
                );
            }
        }
        Ok(ChannelRelease::Available(active.offer(
            Change::Install(channel),
            Target::Prebuilt(Box::new(offer)),
        )))
    }

    pub(super) fn signed_record(&self, feed: &Feed, path: &Path) -> Result<Offer> {
        let generation = path
            .parent()
            .context("Read the signed release generation")?;
        ensure!(
            path.file_name().is_some_and(|name| name == super::BUNDLE)
                && generation.parent() == Some(self.generations()?.as_path())
                && path.canonicalize()? == path,
            "Use a signed desktop pair in a managed generation"
        );
        kade_paths::check_private_directory(generation)?;
        kade_paths::check_private_directory(path)?;
        let proof = kade_paths::read_private(&generation.join(PROOF), Feed::MAX_RECORD_BYTES)?
            .context("The desktop release has no signed record")?;
        feed.verify(ReleaseTarget::desktop()?, &proof)
    }
}

pub(super) fn retain(feed: &Feed, origin: &Path, pair: &Path) -> Result<()> {
    let offer = feed.release(feed.sequence(), ReleaseTarget::desktop()?)?;
    offer.retain_tree(origin, pair)?;
    write_proof(&offer, pair)
}

pub(super) fn stage(feed: &Feed, offer: &Offer, pair: &Path) -> Result<()> {
    feed.download(offer)?.extract(pair)?;
    write_proof(offer, pair)
}

fn write_proof(offer: &Offer, pair: &Path) -> Result<()> {
    let generation = pair
        .parent()
        .context("Read the signed release generation")?;
    kade_paths::install_private(&generation.join(PROOF), offer.evidence())?;
    Ok(())
}
