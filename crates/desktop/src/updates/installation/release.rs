//! Validate a realized package before it can become the selected pair.

use super::{BUNDLE, Installation, Layout, Source};
use crate::updates::source::Revision;
use anyhow::{Context as _, Result, ensure};
use kade_release::{Offer as SignedOffer, Sequence};
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::updates) struct Release {
    path: PathBuf,
    cli: PathBuf,
    identity: Identity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Identity {
    Catalog,
    Source(Revision),
    Signed(Box<SignedOffer>),
    Seed(Sequence),
}

impl Release {
    pub(super) fn seed(path: &Path, layout: Layout, sequence: Sequence) -> Self {
        Self {
            path: path.to_owned(),
            cli: layout.cli(path),
            identity: Identity::Seed(sequence),
        }
    }

    pub(super) fn sequence(&self) -> Option<Sequence> {
        match &self.identity {
            Identity::Signed(offer) => Some(offer.sequence()),
            Identity::Seed(sequence) => Some(*sequence),
            Identity::Catalog | Identity::Source(_) => None,
        }
    }

    pub(in crate::updates) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn cli(&self) -> &Path {
        &self.cli
    }

    pub(in crate::updates) const fn revision(&self) -> Option<&Revision> {
        match &self.identity {
            Identity::Source(revision) => Some(revision),
            _ => None,
        }
    }

    pub(in crate::updates) fn signed(&self) -> Option<&SignedOffer> {
        match &self.identity {
            Identity::Signed(offer) => Some(offer),
            _ => None,
        }
    }

    pub(in crate::updates) fn label(&self) -> String {
        match &self.identity {
            Identity::Catalog => self
                .path
                .file_name()
                .expect("release directory")
                .to_string_lossy()
                .into_owned(),
            Identity::Source(revision) => revision.label(),
            Identity::Signed(offer) => offer.label(),
            Identity::Seed(sequence) => format!("Release {sequence}"),
        }
    }
}

impl Installation {
    pub(super) fn release(&self, path: &Path) -> Result<Release> {
        if let Source::Prebuilt(feed) = &self.source {
            let offer = self.signed_record(feed, path)?;
            offer.verify_tree(path)?;
            return Ok(Release {
                path: path.to_owned(),
                cli: self.layout.cli(path),
                identity: Identity::Signed(Box::new(offer)),
            });
        }
        let (cli, revision) = match (&self.source, self.layout) {
            (Source::Catalog(catalog), Layout::Bundle) => {
                let releases = catalog.join("releases");
                ensure!(
                    path.parent() == Some(releases.as_path()),
                    "Use a release in the local catalog"
                );
                trusted_directory(&releases, self.administrator)?;
                (bundle(path, self.administrator)?, None)
            }
            (Source::Mac, Layout::Bundle) => self.personal_bundle(path)?,
            (_, Layout::Nix) => self.nix_pair(path)?,
            _ => anyhow::bail!("Use a package that matches the update installation"),
        };
        Ok(Release {
            path: path.to_owned(),
            cli,
            identity: revision.map_or(Identity::Catalog, Identity::Source),
        })
    }

    fn personal_bundle(&self, path: &Path) -> Result<(PathBuf, Option<Revision>)> {
        let generation = path.parent().context("Read the bundle generation")?;
        ensure!(
            path.file_name().is_some_and(|name| name == BUNDLE)
                && generation.parent() == Some(self.generations()?.as_path())
                && path.canonicalize()? == path,
            "Use a bundle from a personal generation"
        );
        kade_paths::check_private_directory(generation)?;
        let owner = kade_paths::check_private_directory(path)?.uid();
        let revision = kade_paths::read_private(&path.join("revision"), 41)?
            .context("Read the personal bundle revision")?;
        let revision = Revision::try_from(
            String::from_utf8(revision)?
                .trim_end_matches('\n')
                .to_owned(),
        )?;
        Ok((bundle(path, owner)?, Some(revision)))
    }

    fn nix_pair(&self, path: &Path) -> Result<(PathBuf, Option<Revision>)> {
        let version = store_package(&self.store, path, "kade-desktop")?;
        trusted_directory(path, self.administrator)?;
        trusted_directory(&path.join("bin"), self.administrator)?;
        trusted_executable(&Layout::Nix.desktop(path), self.administrator)?;
        trusted_executable(&path.join("bin/.kade-desktop-wrapped"), self.administrator)?;

        let cli = fs::read_link(Layout::Nix.cli(path)).context("Read the packaged CLI")?;
        let cli_package = cli.ancestors().nth(2).context("Use a paired Nix package")?;
        ensure!(
            store_package(&self.store, cli_package, "kade-cli")? == version
                && cli == Layout::Nix.cli(cli_package),
            "Use the CLI paired with the desktop package"
        );
        trusted_directory(cli_package, self.administrator)?;
        trusted_directory(&cli_package.join("bin"), self.administrator)?;
        trusted_executable(&cli, self.administrator)?;

        let source = read_source_id(path, self.administrator)?;
        ensure!(
            source == read_source_id(cli_package, self.administrator)?,
            "The desktop and CLI have different source revisions"
        );
        let revision = matches!(self.source, Source::Nix(_))
            .then(|| Revision::try_from(source))
            .transpose()
            .context("Read the packaged Git revision")?;
        Ok((cli, revision))
    }
}

fn bundle(path: &Path, owner: u32) -> Result<PathBuf> {
    for directory in [
        path.to_owned(),
        path.join("Kade.app"),
        path.join("Kade.app/Contents"),
        path.join("Kade.app/Contents/MacOS"),
        path.join("Kade.app/Contents/Helpers"),
    ] {
        trusted_directory(&directory, owner)?;
    }
    trusted_executable(&Layout::Bundle.desktop(path), owner)?;
    let cli = Layout::Bundle.cli(path);
    trusted_executable(&cli, owner)?;
    Ok(cli)
}

pub(super) fn read_source_id(package: &Path, administrator: u32) -> Result<String> {
    trusted_directory(&package.join("lib"), administrator)?;
    trusted_directory(&package.join("lib/kade"), administrator)?;
    let path = package.join("lib/kade/revision");
    let metadata = trusted_metadata(&path, administrator)?;
    ensure!(
        metadata.is_file() && metadata.len() <= 128,
        "Expected a Kade source ID file"
    );
    let source = fs::read_to_string(path)?;
    let source = source.trim_end_matches('\n');
    ensure!(!source.is_empty(), "Expected a Kade source ID");
    Ok(source.to_owned())
}

fn trusted_metadata(path: &Path, administrator: u32) -> Result<Metadata> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("Read {}", path.display()))?;
    ensure!(
        meta.uid() == administrator && meta.mode() & 0o022 == 0,
        "Expected an administrator-owned path at {}",
        path.display()
    );
    Ok(meta)
}

pub(super) fn trusted_directory(path: &Path, administrator: u32) -> Result<()> {
    ensure!(
        trusted_metadata(path, administrator)?.is_dir(),
        "Expected a directory at {}",
        path.display()
    );
    Ok(())
}

fn trusted_executable(path: &Path, administrator: u32) -> Result<()> {
    let meta = trusted_metadata(path, administrator)?;
    ensure!(
        meta.is_file() && meta.mode() & 0o111 != 0,
        "Expected an executable file at {}",
        path.display()
    );
    Ok(())
}

pub(super) fn store_package<'a>(store: &Path, path: &'a Path, name: &str) -> Result<&'a str> {
    let package = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let (hash, package) = package.split_once('-').context("Use a Nix store package")?;
    ensure!(
        path.parent() == Some(store)
            && hash.len() == 32
            && hash
                .bytes()
                .all(|byte| b"0123456789abcdfghijklmnpqrsvwxyz".contains(&byte)),
        "Use a Nix store package"
    );
    package
        .strip_prefix(name)
        .and_then(|suffix| suffix.strip_prefix('-'))
        .filter(|version| {
            !version.is_empty()
                && !Path::new(version)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("drv"))
        })
        .context("Use the paired Kade Nix packages")
}
