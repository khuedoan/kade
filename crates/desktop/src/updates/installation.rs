//! Switch a paired release through one local installation link.

mod package;
mod prebuilt;
mod release;

pub(crate) use self::package::relaunch;
pub(super) use self::package::{Delivery, Package};
use self::release::{Release, trusted_directory};
use super::Channel;
use super::source::mac::MacCandidate;
use super::source::{Candidate, ChannelCandidate, Nix};
use crate::running_pair::RunningPair;
use anyhow::{Context as _, Result, ensure};
use kade_release::{Feed, Offer as SignedOffer};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const STORE: &str = "/nix/store";
const BUNDLE: &str = "bundle";

#[derive(Clone, Copy)]
enum Layout {
    Bundle,
    Nix,
    Portable,
}

impl Layout {
    fn desktop(self, release: &Path) -> PathBuf {
        match self {
            Self::Bundle => release.join("Kade.app/Contents/MacOS/Kade"),
            Self::Nix | Self::Portable => release.join("bin/kade-desktop"),
        }
    }

    fn cli(self, release: &Path) -> PathBuf {
        match self {
            Self::Bundle => release.join("Kade.app/Contents/Helpers/kade"),
            Self::Nix | Self::Portable => release.join("bin/kade"),
        }
    }
}

#[derive(Clone)]
enum Source {
    Catalog(PathBuf),
    Nix(Nix),
    Mac,
    Prebuilt(Box<Feed>),
}

#[derive(Clone)]
pub(super) struct Installation {
    root: PathBuf,
    source: Source,
    store: PathBuf,
    administrator: u32,
    layout: Layout,
    running: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Active {
    generation: Option<PathBuf>,
    release: Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Install(Channel),
    Rollback,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Offer {
    change: Change,
    target: Target,
    current: Active,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Local(Release),
    Nix(Box<Candidate>),
    Mac(Box<MacCandidate>),
    Prebuilt(Box<SignedOffer>),
}

impl Offer {
    pub(super) fn label(&self) -> String {
        match &self.target {
            Target::Local(release) => release.label(),
            Target::Nix(candidate) => candidate.revision().label(),
            Target::Mac(candidate) => candidate.revision().label(),
            Target::Prebuilt(offer) => offer.label(),
        }
    }

    pub(super) fn review(&self) -> String {
        match &self.target {
            Target::Local(release) => {
                if let Some(offer) = release.signed() {
                    return offer.review();
                }
                let identity = release
                    .revision()
                    .map_or_else(|| release.label(), |revision| revision.as_str().to_owned());
                format!("Release: {identity}\nPath: {}", release.path().display())
            }
            Target::Nix(candidate) => format!(
                "Source: {}\nRevision: {}\nPackage: {}",
                candidate.source(),
                candidate.revision().as_str(),
                candidate.path().display(),
            ),
            Target::Mac(candidate) => candidate.review(),
            Target::Prebuilt(offer) => offer.review(),
        }
    }
}

pub(super) enum ChannelRelease {
    Unchecked,
    Empty,
    Current,
    Older,
    Available(Offer),
}

pub(super) struct Check {
    current: Release,
    pub(super) reopen: bool,
    pub(super) channel: Result<ChannelRelease>,
    pub(super) rollback: Result<Option<Offer>>,
}

impl Check {
    pub(super) fn current_label(&self) -> String {
        self.current.label()
    }
}

impl Installation {
    pub(super) fn open(root: &Path, catalog: Option<&Path>, running: &RunningPair) -> Result<Self> {
        let mut layout = if cfg!(target_os = "macos") {
            Layout::Bundle
        } else {
            Layout::Nix
        };
        let source = match catalog {
            Some(catalog) => {
                ensure!(
                    catalog.is_absolute(),
                    "Use an absolute update catalog directory"
                );
                let catalog = catalog.canonicalize()?;
                for ancestor in catalog.ancestors() {
                    trusted_directory(ancestor, 0)?;
                }
                Source::Catalog(catalog)
            }
            None if root
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"signed-")) =>
            {
                let feed = Feed::packaged()?.context("This package has no signed release feed")?;
                layout = Layout::prebuilt()?;
                Source::Prebuilt(Box::new(feed))
            }
            None => match layout {
                Layout::Bundle => Source::Mac,
                Layout::Nix => Source::Nix(Nix::native()?),
                Layout::Portable => anyhow::bail!("Expected a signed Linux desktop pair"),
            },
        };
        Self::open_with(root, source, running, layout, Path::new(STORE), 0)
    }

    fn open_with(
        root: &Path,
        source: Source,
        pair: &RunningPair,
        layout: Layout,
        store: &Path,
        administrator: u32,
    ) -> Result<Self> {
        ensure!(root.is_absolute(), "Use an absolute installation directory");
        let root = root.canonicalize()?;
        if let Source::Catalog(catalog) = &source {
            ensure!(
                !root.starts_with(catalog) && !catalog.starts_with(&root),
                "Use separate installation and catalog directories"
            );
        }
        kade_paths::check_private_directory(&root)?;
        kade_paths::check_private_directory(&root.join("generations"))?;

        let executable = pair.desktop();
        ensure!(
            executable.canonicalize()? == executable,
            "Launch the managed desktop from its resolved release path"
        );
        let depth = match layout {
            Layout::Bundle => 4,
            Layout::Nix | Layout::Portable => 2,
        };
        let running = executable
            .ancestors()
            .nth(depth)
            .context("Use the managed desktop build")?;
        let installation = Self {
            root,
            source,
            store: store.to_owned(),
            administrator,
            layout,
            running: running.to_owned(),
        };
        let release = installation.release(running)?;
        let desktop = layout.desktop(release.path());
        ensure!(
            executable == desktop
                || matches!(layout, Layout::Nix)
                    && executable == release.path().join("bin/.kade-desktop-wrapped"),
            "Use the managed desktop build"
        );
        ensure!(
            pair.cli() == release.cli(),
            "Use the CLI paired with the running desktop"
        );
        Ok(installation)
    }

    pub(super) const fn is_personal(&self) -> bool {
        matches!(self.source, Source::Nix(_) | Source::Mac)
    }

    pub(super) const fn opens_with_local_status(&self) -> bool {
        !matches!(self.source, Source::Catalog(_))
    }

    pub(super) fn cli_path(&self) -> PathBuf {
        if matches!(self.source, Source::Prebuilt(_)) && !self.root.join("current").exists() {
            return self.layout.cli(&self.running);
        }
        self.layout.cli(&self.root.join("current/release"))
    }

    pub(super) fn check(&self, channel: Channel) -> Result<Check> {
        let active = self.active()?;
        let channel = self.channel_offer(channel, &active);
        Ok(self.status(active, channel))
    }

    pub(super) fn local_status(&self) -> Result<Check> {
        Ok(self.status(self.active()?, Ok(ChannelRelease::Unchecked)))
    }

    fn status(&self, active: Active, channel: Result<ChannelRelease>) -> Check {
        Check {
            channel,
            rollback: self.rollback_offer(&active),
            reopen: active.release.path() != self.running,
            current: active.release,
        }
    }

    pub(super) fn apply(&self, offer: &Offer) -> Result<String> {
        if matches!(self.source, Source::Prebuilt(_)) {
            kade_paths::private_directory(&self.root)?;
            let mut installation = self.clone();
            installation.root = self.root.canonicalize()?;
            kade_paths::private_directory(&installation.generations()?)?;
            return installation.apply_locked(offer);
        }
        self.apply_locked(offer)
    }

    fn apply_locked(&self, offer: &Offer) -> Result<String> {
        kade_paths::check_private_directory(&self.root)?;
        kade_paths::check_private_directory(&self.generations()?)?;
        let _lock = kade_paths::lock(&self.root.join("update.lock"))
            .context("Lock the update installation")?;
        let active = self.active()?;
        ensure!(
            active == offer.current,
            "The installation or channel changed. Check again."
        );
        let current = match offer.change {
            Change::Install(channel) => match self.channel_offer(channel, &active)? {
                ChannelRelease::Available(offer) => Some(offer),
                ChannelRelease::Unchecked
                | ChannelRelease::Current
                | ChannelRelease::Empty
                | ChannelRelease::Older => None,
            },
            Change::Rollback => self.rollback_offer(&active)?,
        };
        ensure!(
            current.as_ref() == Some(offer),
            "The installation or channel changed. Check again."
        );

        let generations = self.generations()?;
        let generation = kade_paths::private_tempdir_in(&generations, "release-")?;
        let target = self.stage(&offer.target, generation.path())?;
        let seed = if active.generation.is_none() {
            let Source::Prebuilt(feed) = &self.source else {
                anyhow::bail!("Expected a signed desktop package");
            };
            let seed = kade_paths::private_tempdir_in(&generations, "release-")?;
            let pair = seed.path().join(BUNDLE);
            prebuilt::retain(feed, active.release.path(), &pair)?;
            package::save_origin(&self.root, &self.layout.desktop(active.release.path()))?;
            File::open(seed.path())?.sync_all()?;
            Some(seed)
        } else {
            None
        };
        let previous = seed.as_ref().map_or_else(
            || active.release.path().to_owned(),
            |seed| seed.path().join(BUNDLE),
        );
        symlink(previous, generation.path().join("previous"))?;
        File::open(generation.path())?.sync_all()?;
        File::open(generations)?.sync_all()?;

        let parent = File::open(&self.root)?;
        let stage = kade_paths::private_tempdir_in(&self.root, ".switch-")?;
        let next = stage.path().join("current");
        symlink(generation.path(), &next)?;
        fs::rename(&next, self.root.join("current")).context("Switch the desktop and CLI")?;
        drop(generation.keep());
        if let Some(seed) = seed {
            drop(seed.keep());
        }
        if let Err(error) = parent.sync_all() {
            tracing::warn!(%error, "Cannot sync the selected release directory");
        }
        Ok(target.label())
    }

    fn stage(&self, target: &Target, generation: &Path) -> Result<Release> {
        let link = generation.join("release");
        match target {
            Target::Local(release) => {
                symlink(release.path(), link)?;
                Ok(release.clone())
            }
            Target::Nix(candidate) => {
                let Source::Nix(nix) = &self.source else {
                    anyhow::bail!("The update requires a personal Nix installation");
                };
                nix.realize(candidate, &link)?;
                ensure!(
                    fs::read_link(link)? == candidate.path(),
                    "Nix built a different package. Check again."
                );
                let release = self.release(candidate.path())?;
                ensure!(
                    release.revision() == Some(candidate.revision()),
                    "Nix built a package with a different source revision"
                );
                Ok(release)
            }
            Target::Prebuilt(offer) => {
                let Source::Prebuilt(feed) = &self.source else {
                    anyhow::bail!("Expected a signed update installation");
                };
                let pair = generation.join(BUNDLE);
                prebuilt::stage(feed, offer, &pair)?;
                let release = self.release(&pair)?;
                symlink(pair, &link)?;
                Ok(release)
            }
            Target::Mac(candidate) => {
                let bundle = generation.join(BUNDLE);
                candidate.build(&bundle)?;
                let release = self.release(&bundle)?;
                symlink(bundle, link)?;
                Ok(release)
            }
        }
    }

    fn generations(&self) -> Result<PathBuf> {
        Ok(self.root.canonicalize()?.join("generations"))
    }

    fn active(&self) -> Result<Active> {
        let installed = self.root.try_exists()?;
        if installed {
            kade_paths::check_private_directory(&self.root)?;
        }
        let Some(generation) = optional_link(&self.root.join("current"))? else {
            let Source::Prebuilt(feed) = &self.source else {
                anyhow::bail!("The installation has no current release");
            };
            ensure!(
                !installed || !self.running.starts_with(self.generations()?),
                "The signed installation has no current release"
            );
            return Ok(Active {
                generation: None,
                release: Release::seed(&self.running, self.layout, feed.sequence()),
            });
        };
        kade_paths::check_private_directory(&self.generations()?)?;
        ensure!(
            generation.parent() == Some(self.generations()?.as_path())
                && generation.canonicalize()? == generation,
            "The current release must refer to a managed generation"
        );
        kade_paths::check_private_directory(&generation)?;
        let release = fs::read_link(generation.join("release"))?;
        Ok(Active {
            release: self.release(&release)?,
            generation: Some(generation),
        })
    }

    fn channel_offer(&self, channel: Channel, active: &Active) -> Result<ChannelRelease> {
        match &self.source {
            Source::Catalog(catalog) => self.catalog_offer(catalog, channel, active),
            Source::Nix(nix) => self.nix_offer(nix, channel, active),
            Source::Prebuilt(feed) => self.prebuilt_offer(feed, channel, active),
            Source::Mac => {
                let Some(candidate) = MacCandidate::resolve(&self.root, channel)? else {
                    return Ok(ChannelRelease::Empty);
                };
                Ok(if active.release.revision() == Some(candidate.revision()) {
                    ChannelRelease::Current
                } else {
                    ChannelRelease::Available(
                        active.offer(Change::Install(channel), Target::Mac(Box::new(candidate))),
                    )
                })
            }
        }
    }

    fn catalog_offer(
        &self,
        catalog: &Path,
        channel: Channel,
        active: &Active,
    ) -> Result<ChannelRelease> {
        let link = catalog.join(channel.file_name());
        let Some(target) = optional_link(&link)? else {
            return Ok(ChannelRelease::Empty);
        };
        let target = self
            .release(&target)
            .with_context(|| format!("Invalid {} release", channel.label()))?;
        Ok(if target == active.release {
            ChannelRelease::Current
        } else {
            ChannelRelease::Available(active.offer(Change::Install(channel), Target::Local(target)))
        })
    }

    fn nix_offer(&self, nix: &Nix, channel: Channel, active: &Active) -> Result<ChannelRelease> {
        let revision = active
            .release
            .revision()
            .context("Read the installed Git revision")?;
        Ok(match nix.candidate(&self.root, channel, revision)? {
            ChannelCandidate::Empty => ChannelRelease::Empty,
            ChannelCandidate::Current => ChannelRelease::Current,
            ChannelCandidate::Older => ChannelRelease::Older,
            ChannelCandidate::Available(candidate) => {
                release::store_package(&self.store, candidate.path(), "kade-desktop")?;
                ChannelRelease::Available(
                    active.offer(Change::Install(channel), Target::Nix(Box::new(candidate))),
                )
            }
        })
    }

    fn rollback_offer(&self, active: &Active) -> Result<Option<Offer>> {
        let Some(path) = active.previous()? else {
            return Ok(None);
        };
        let target = self.release(&path).context("Invalid previous release")?;
        ensure!(
            target != active.release,
            "The previous release matches the installed release"
        );
        Ok(Some(active.offer(Change::Rollback, Target::Local(target))))
    }
}

impl Active {
    fn previous(&self) -> Result<Option<PathBuf>> {
        self.generation.as_ref().map_or_else(
            || Ok(None),
            |generation| optional_link(&generation.join("previous")),
        )
    }

    fn offer(&self, change: Change, target: Target) -> Offer {
        Offer {
            change,
            target,
            current: self.clone(),
        }
    }
}

fn optional_link(path: &Path) -> Result<Option<PathBuf>> {
    match fs::read_link(path) {
        Ok(link) => Ok(Some(link)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Read link at {}", path.display())),
    }
}

#[cfg(test)]
pub(super) mod tests;
