//! Read personal channel configuration and resolve Linux Nix packages.

mod command;
pub(super) mod mac;

use super::Channel;
use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use std::env::consts::ARCH;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Revision(String);

impl TryFrom<String> for Revision {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        ensure!(
            value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Expected a full Git revision"
        );
        Ok(Self(value.to_ascii_lowercase()))
    }
}

impl Revision {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    pub(in crate::updates) fn label(&self) -> String {
        format!("Git {}", &self.0[..12])
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Channels {
    repository: Repository,
    stable: Option<String>,
    preview: Option<String>,
    snapshot: Option<String>,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Repository(Url);

impl TryFrom<String> for Repository {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        let url = Url::parse(&value).context("Read the Git repository URL")?;
        ensure!(
            (url.scheme() == "https" && url.has_host()
                || url.scheme() == "file" && !url.has_host() && url.path().starts_with('/'))
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Use an HTTPS Git repository URL or an absolute file URL"
        );
        Ok(Self(url))
    }
}

impl Channels {
    fn read(directory: &Path) -> Result<Self> {
        let path = directory.join("channels.json");
        let bytes = kade_paths::read_private(&path, 4096)?
            .with_context(|| format!("Set your trusted Git repository in {}", path.display()))?;
        serde_json::from_slice(&bytes).context("Read personal update channels")
    }

    fn reference(&self, channel: Channel) -> Result<Option<&str>> {
        let Some(reference) = (match channel {
            Channel::Stable => self.stable.as_deref(),
            Channel::Preview => self.preview.as_deref(),
            Channel::Snapshot => self.snapshot.as_deref(),
        }) else {
            return Ok(None);
        };
        ensure!(
            !reference.is_empty()
                && reference.len() <= 200
                && reference
                    .bytes()
                    .all(|byte| { byte.is_ascii_alphanumeric() || b"/-._".contains(&byte) }),
            "Use a Git branch or tag for the {} channel",
            channel.label()
        );
        Ok(Some(reference))
    }

    fn source(&self, channel: Channel) -> Result<Option<Url>> {
        let Some(reference) = self.reference(channel)? else {
            return Ok(None);
        };
        let mut source = self.repository.0.clone();
        source.query_pairs_mut().append_pair("ref", reference);
        Ok(Some(source))
    }

    fn installed_source(&self, revision: &Revision) -> Url {
        let mut source = self.repository.0.clone();
        source
            .query_pairs_mut()
            .append_pair("allRefs", "1")
            .append_pair("rev", revision.as_str());
        source
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    revision: Revision,
    last_modified: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Candidate {
    channel_source: Url,
    revision: Revision,
    path: PathBuf,
}

impl Candidate {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) const fn revision(&self) -> &Revision {
        &self.revision
    }

    pub(super) const fn source(&self) -> &Url {
        &self.channel_source
    }
}

pub(super) enum ChannelCandidate {
    Empty,
    Current,
    Older,
    Available(Candidate),
}

#[derive(Clone)]
pub(super) struct Nix {
    executable: OsString,
    system: &'static str,
}

impl Nix {
    pub(super) fn native() -> Result<Self> {
        ensure!(
            cfg!(target_os = "linux"),
            "Personal update channels require the Linux Nix package"
        );
        let system = match ARCH {
            "x86_64" => "x86_64-linux",
            "aarch64" => "aarch64-linux",
            _ => anyhow::bail!("Kade has no Nix desktop package for this system"),
        };
        Ok(Self {
            executable: "nix".into(),
            system,
        })
    }

    pub(super) fn candidate(
        &self,
        directory: &Path,
        channel: Channel,
        current: &Revision,
    ) -> Result<ChannelCandidate> {
        let channels = Channels::read(directory)?;
        let Some(channel_source) = channels.source(channel)? else {
            return Ok(ChannelCandidate::Empty);
        };
        let latest = self.metadata(&channel_source, true)?;
        if &latest.revision == current {
            return Ok(ChannelCandidate::Current);
        }
        let installed = self.metadata(&channels.installed_source(current), false)?;
        ensure!(
            &installed.revision == current,
            "Nix resolved a different installed revision"
        );
        if latest.last_modified <= installed.last_modified {
            return Ok(ChannelCandidate::Older);
        }
        let installable = self.installable(&channel_source, &latest.revision);
        let attribute = format!("{installable}.outPath");
        let output = self.query(["eval", "--raw", &attribute], false)?;
        let path = PathBuf::from(String::from_utf8(output).context("Read the Nix output path")?);
        Ok(ChannelCandidate::Available(Candidate {
            channel_source,
            revision: latest.revision,
            path,
        }))
    }

    pub(super) fn realize(&self, candidate: &Candidate, link: &Path) -> Result<()> {
        self.build(
            self.installable(candidate.source(), candidate.revision()),
            link,
        )
    }

    pub(super) fn retain(&self, package: &Path, link: &Path) -> Result<()> {
        self.build(package, link)?;
        ensure!(
            fs::read_link(link)? == package,
            "Nix selected a different installed package"
        );
        Ok(())
    }

    fn build(&self, installable: impl AsRef<OsStr>, link: &Path) -> Result<()> {
        let data = tempfile::tempdir()?;
        command::nix(&self.executable, data.path(), ["build"])?
            .arg("--out-link")
            .arg(link)
            .arg(installable)
            .output()
            .context("Start Nix to build the desktop and CLI")
            .and_then(|output| {
                command::succeeded(
                    output.status,
                    &output.stderr,
                    "Build the desktop and CLI",
                    "Nix",
                )
            })
    }

    fn metadata(&self, source: &Url, refresh: bool) -> Result<Metadata> {
        let mut args = vec!["flake", "metadata", "--json"];
        if refresh {
            args.push("--refresh");
        }
        let flake = format!("git+{source}");
        args.push(&flake);
        let require_fresh = refresh && source.scheme() == "https";
        serde_json::from_slice(&self.query(args, require_fresh)?)
            .context("Read the Git revision from Nix")
    }

    fn installable(&self, source: &Url, revision: &Revision) -> String {
        let mut pinned = source.clone();
        pinned
            .query_pairs_mut()
            .append_pair("rev", revision.as_str());
        format!("git+{pinned}#packages.{}.desktop", self.system)
    }

    #[cfg(all(test, feature = "visual-tests"))]
    pub(super) fn fixture(executable: &Path) -> Self {
        Self {
            executable: executable.into(),
            system: "aarch64-linux",
        }
    }
}
