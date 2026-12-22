//! Adopt the running package without replacing its files.

use super::release::{Release, read_source_id, store_package};
use super::{BUNDLE, Installation, Layout, STORE, Source, optional_link};
use crate::running_pair::RunningPair;
use crate::updates::source::{Nix, Revision, mac};
use anyhow::{Context as _, Result, ensure};
use kade_release::{Feed, Sequence};
use std::env;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROJECT: &str = "https://github.com/khuedoan/kade.git";
const MAC_REVISION: &str = "Kade.app/Contents/Resources/kade-revision";

pub(crate) fn relaunch() -> Result<()> {
    if env::var_os("KADE_UPDATE_INSTALLATION").is_some()
        || env::var_os("KADE_UPDATE_CATALOG").is_some()
        || env::var_os("KADE_UPDATE_BYPASS").is_some_and(|value| value == "1")
    {
        return Ok(());
    }
    if let Some(package) = Package::detect(RunningPair::current()?, &kade_paths::state()?)?
        && let Some(mut selected) = package.selected()?
    {
        return Err(selected.args(env::args_os().skip(1)).exec())
            .context("Open the selected Kade release");
    }
    Ok(())
}

pub(in crate::updates) enum Delivery {
    External,
    Package(Package),
    Installed(Installation),
}

#[derive(Clone)]
pub(in crate::updates) struct Package {
    installation: Installation,
    seed: Seed,
}

#[derive(Clone)]
enum Seed {
    Source(Revision),
    Signed(Sequence),
}

impl Seed {
    fn matches(&self, release: &Release) -> bool {
        match self {
            Self::Source(revision) => release.revision() == Some(revision),
            Self::Signed(sequence) => release
                .signed()
                .is_some_and(|offer| offer.sequence() == *sequence),
        }
    }
}

impl Package {
    pub(in crate::updates) fn detect(pair: &RunningPair, state: &Path) -> Result<Option<Self>> {
        let desktop = pair.desktop();
        if let Some(feed) = Feed::packaged()? {
            return Self::prebuilt(pair, state, feed);
        }
        if cfg!(target_os = "macos") && desktop.ends_with("Kade.app/Contents/MacOS/Kade") {
            let parent = desktop.ancestors().nth(4).context("Locate Kade.app")?;
            let Some(revision) = bundle_revision(parent)? else {
                return Ok(None);
            };
            ensure!(
                pair.cli() == Layout::Bundle.cli(parent),
                "The Mac app requires its own CLI"
            );
            return Ok(Some(Self {
                installation: Installation {
                    root: state.join("updates").join(revision.as_str()),
                    running: parent.to_owned(),
                    layout: Layout::Bundle,
                    source: Source::Mac,
                    store: STORE.into(),
                    administrator: 0,
                },
                seed: Seed::Source(revision),
            }));
        }
        if cfg!(target_os = "linux") && desktop.starts_with(STORE) {
            return Self::nix(pair, state, Path::new(STORE), 0, Nix::native()?);
        }
        Ok(None)
    }

    pub(super) fn prebuilt(pair: &RunningPair, state: &Path, feed: Feed) -> Result<Option<Self>> {
        let desktop = pair.desktop();
        let layout = Layout::prebuilt()?;
        let depth = match layout {
            Layout::Bundle => 4,
            Layout::Nix | Layout::Portable => 2,
        };
        let Some(parent) = desktop.ancestors().nth(depth) else {
            return Ok(None);
        };
        if desktop != layout.desktop(parent) {
            return Ok(None);
        }
        ensure!(
            pair.cli() == layout.cli(parent),
            "Use the CLI from the signed package"
        );
        let root = state.join("updates").join(feed.installation_id());
        let seed = Seed::Signed(feed.sequence());
        Ok(Some(Self {
            installation: Installation {
                root,
                running: parent.to_owned(),
                layout,
                source: Source::Prebuilt(Box::new(feed)),
                store: STORE.into(),
                administrator: 0,
            },
            seed,
        }))
    }

    pub(super) fn nix(
        pair: &RunningPair,
        state: &Path,
        store: &Path,
        administrator: u32,
        nix: Nix,
    ) -> Result<Option<Self>> {
        let desktop = pair.desktop();
        let Some(package) = desktop.ancestors().nth(2) else {
            return Ok(None);
        };
        if store_package(store, package, "kade-desktop").is_err()
            || !(desktop.ends_with("bin/.kade-desktop-wrapped")
                || desktop.ends_with("bin/kade-desktop"))
        {
            return Ok(None);
        }
        let Ok(revision) = Revision::try_from(read_source_id(package, administrator)?) else {
            return Ok(None);
        };
        let installation = Installation {
            root: state.join("updates").join(revision.as_str()),
            running: package.to_owned(),
            layout: Layout::Nix,
            source: Source::Nix(nix),
            store: store.to_owned(),
            administrator,
        };
        ensure!(
            installation.release(package)?.cli() == pair.cli(),
            "Use the packaged CLI"
        );
        Ok(Some(Self {
            installation,
            seed: Seed::Source(revision),
        }))
    }

    pub(in crate::updates) fn review(&self) -> String {
        let tools = match self.installation.layout {
            Layout::Bundle => "Builds require Nix and Xcode with the Metal toolchain.",
            Layout::Nix | Layout::Portable => "Builds require Nix.",
        };
        format!(
            "Check {PROJECT} for updates. Review each commit before building it. {tools}\n\nKeep the desktop and CLI in {}. Reopen this package to use the selected release. The original files stay in place.",
            self.installation.root.display()
        )
    }

    fn origin(&self) -> PathBuf {
        self.installation.layout.desktop(&self.installation.running)
    }

    pub(in crate::updates) fn delivery(self) -> Result<Delivery> {
        if let Some((installation, _)) = self.installed()? {
            return Ok(Delivery::Installed(installation));
        }
        if matches!(self.seed, Seed::Signed(_)) {
            return Ok(Delivery::Installed(self.installation));
        }
        Ok(Delivery::Package(self))
    }

    fn installed(&self) -> Result<Option<(Installation, Release)>> {
        let root = &self.installation.root;
        if !root.try_exists()? {
            return Ok(None);
        }
        kade_paths::check_private_directory(root)?;
        if optional_link(&root.join("current"))?.is_none() {
            return Ok(None);
        }
        ensure!(
            fs::read_link(root.join("origin"))? == self.origin(),
            "This update directory belongs to another package"
        );
        let mut installation = self.installation.clone();
        installation.root = root.canonicalize()?;
        let active = installation.active()?;
        if self.seed.matches(&active.release) {
            active.release.path().clone_into(&mut installation.running);
        }
        Ok(Some((installation, active.release)))
    }

    pub(in crate::updates) fn selected(&self) -> Result<Option<Command>> {
        let Some((installation, selected)) = self.installed()? else {
            return Ok(None);
        };
        if self.seed.matches(&selected) {
            return Ok(None);
        }
        let mut command = Command::new(installation.layout.desktop(selected.path()));
        command.env("KADE_UPDATE_INSTALLATION", installation.root);
        Ok(Some(command))
    }

    pub(in crate::updates) fn enable(self) -> Result<Installation> {
        let root = &self.installation.root;
        kade_paths::private_directory(root)?;
        let _lock = kade_paths::lock(&root.join("update.lock"))?;
        if let Some((existing, _)) = self.installed()? {
            return Ok(existing);
        }

        save_origin(root, &self.origin())?;
        if matches!(self.seed, Seed::Source(_)) {
            configure_source_channels(root)?;
        }

        let mut installation = self.installation;
        installation.root = installation.root.canonicalize()?;
        let generations = installation.generations()?;
        kade_paths::private_directory(&generations)?;
        let first = kade_paths::private_tempdir_in(&generations, "release-")?;
        let link = first.path().join("release");
        match (&installation.source, &self.seed) {
            (Source::Mac, Seed::Source(revision)) => {
                let bundle = first.path().join(BUNDLE);
                mac::retain(&installation.running, &bundle, revision)?;
                ensure!(
                    bundle_revision(&bundle)?.as_ref() == Some(revision),
                    "The app changed during setup. Reopen it and try again."
                );
                symlink(&bundle, &link)?;
            }
            (Source::Nix(nix), Seed::Source(_)) => nix.retain(&installation.running, &link)?,
            _ => anyhow::bail!("The package does not match the update source"),
        }
        let release = installation.release(&fs::read_link(&link)?)?;
        ensure!(
            self.seed.matches(&release),
            "The installed package changed during setup"
        );
        File::open(first.path())?.sync_all()?;
        File::open(generations)?.sync_all()?;
        symlink(first.path(), installation.root.join("current"))?;
        drop(first.keep());
        File::open(&installation.root)?.sync_all()?;
        release.path().clone_into(&mut installation.running);
        Ok(installation)
    }
}

pub(super) fn save_origin(root: &Path, origin: &Path) -> Result<()> {
    let record = root.join("origin");
    if let Some(saved) = optional_link(&record)? {
        ensure!(
            saved == origin,
            "Another package owns this update directory"
        );
    } else {
        symlink(origin, record)?;
    }
    Ok(())
}

fn configure_source_channels(root: &Path) -> Result<()> {
    let channels = root.join("channels.json");
    let configuration = serde_json::to_vec(&serde_json::json!({
        "repository": PROJECT, "stable": "master", "preview": "dev"
    }))?;
    if let Some(previous) = kade_paths::read_private(&channels, 4096)? {
        ensure!(
            previous == configuration,
            "Existing update channels differ from the project"
        );
    } else {
        kade_paths::install_private(&channels, &configuration)?;
    }
    Ok(())
}

fn bundle_revision(root: &Path) -> Result<Option<Revision>> {
    let path = root.join(MAC_REVISION);
    if !path.try_exists()? {
        return Ok(None);
    }
    let metadata = fs::symlink_metadata(&path)?;
    ensure!(
        metadata.is_file() && metadata.len() <= 41,
        "Expected the app revision"
    );
    Revision::try_from(fs::read_to_string(path)?.trim_end_matches('\n').to_owned()).map(Some)
}
