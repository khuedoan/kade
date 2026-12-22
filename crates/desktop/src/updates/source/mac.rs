//! Resolve Git refs and build an approved Mac bundle in a private checkout.

use super::{Channels, Revision, command};
use crate::updates::Channel;
use anyhow::{Context as _, Result, ensure};
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{env, fs};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::updates) struct MacCandidate {
    repository: Url,
    reference: String,
    revision: Revision,
}

impl MacCandidate {
    pub(in crate::updates) const fn revision(&self) -> &Revision {
        &self.revision
    }

    pub(in crate::updates) fn review(&self) -> String {
        format!(
            "Source: {}\nRef: {}\nRevision: {}\n\nBuild this revision locally with just mac.",
            self.repository,
            self.reference,
            self.revision.as_str(),
        )
    }

    pub(in crate::updates) fn resolve(root: &Path, channel: Channel) -> Result<Option<Self>> {
        let channels = Channels::read(root)?;
        let Some(reference) = channels.reference(channel)? else {
            return Ok(None);
        };
        let reference = match reference {
            full if full.starts_with("refs/") => {
                ensure!(
                    full.starts_with("refs/heads/") || full.starts_with("refs/tags/"),
                    "Use a full branch or tag ref"
                );
                full.to_owned()
            }
            branch => format!("refs/heads/{branch}"),
        };
        let repository = channels.repository.0;
        let peeled = format!("{reference}^{{}}");
        let scratch = tempfile::tempdir()?;
        run(
            git(scratch.path()).args(["check-ref-format", &reference]),
            "Use a valid Git branch or tag ref",
            "Git",
        )?;
        let mut lookup = git(scratch.path());
        lookup.env("GIT_DIR", scratch.path().join("no-repository"));
        lookup.args(["ls-remote", "--", repository.as_str(), &reference, &peeled]);
        let refs = command::query(lookup, "Git", false)?;
        let mut tip = None;
        let mut commit = None;
        for (revision, name) in str::from_utf8(&refs)?
            .lines()
            .filter_map(|line| line.split_once('\t'))
        {
            if name == peeled {
                commit = Some(Revision::try_from(revision.to_owned())?);
            } else if name == reference {
                tip = Some(Revision::try_from(revision.to_owned())?);
            }
        }
        Ok(commit.or(tip).map(|revision| Self {
            repository,
            reference,
            revision,
        }))
    }

    pub(in crate::updates) fn build(&self, bundle: &Path) -> Result<()> {
        let generation = bundle.parent().context("Locate the bundle generation")?;
        let scratch = kade_paths::private_tempdir_in(generation, ".build-")?;
        let checkout = scratch.path().join("source");
        fs::create_dir(&checkout)?;
        run(
            git(&checkout).args(["init", "--quiet", "--template="]),
            "Create the Git checkout",
            "Git",
        )?;
        run(
            git(&checkout).args([
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-auto-gc",
                "--",
                self.repository.as_str(),
                &self.reference,
            ]),
            "Fetch the approved ref",
            "Git",
        )?;
        let revision = run(
            git(&checkout).args(["rev-parse", "--verify", "FETCH_HEAD^{commit}"]),
            "Read the fetched commit",
            "Git",
        )?;
        ensure!(
            str::from_utf8(&revision)?.trim_end() == self.revision.as_str(),
            "The installation or channel changed. Check again."
        );
        run(
            git(&checkout).args(["checkout", "--quiet", "--detach", self.revision.as_str()]),
            "Check out the approved commit",
            "Git",
        )?;
        let target = scratch.path().join("target");
        let mut build = if checkout.join("flake.nix").try_exists()? {
            let mut nix = command::nix(OsStr::new("nix"), scratch.path(), ["develop"])?;
            nix.args([".#tools", "--command", "just"]);
            nix
        } else {
            command::tool(OsStr::new("just"))?
        };
        clear_git_environment(&mut build);
        run(
            build
                .current_dir(&checkout)
                .env("CARGO_TARGET_DIR", &target)
                .stdin(Stdio::null())
                .arg("--justfile")
                .arg(checkout.join("justfile"))
                .arg("mac"),
            "Build the approved desktop and CLI",
            "the Mac build tools",
        )?;

        let app = target.join("release/Kade.app");
        ensure!(
            app.is_dir() && app.canonicalize()? == app,
            "The build did not produce a local Kade.app"
        );
        verify(&app)?;
        kade_paths::private_directory(bundle)?;
        fs::rename(app, bundle.join("Kade.app"))?;
        kade_paths::install_private(&bundle.join("revision"), self.revision.as_str().as_bytes())?;
        Ok(())
    }
}

pub(in crate::updates) fn retain(
    original: &Path,
    bundle: &Path,
    revision: &Revision,
) -> Result<()> {
    let source = original.join("Kade.app");
    verify(&source)?;
    kade_paths::private_directory(bundle)?;
    let copy = bundle.join("Kade.app");
    run(
        Command::new("/usr/bin/ditto").arg(source).arg(&copy),
        "Copy the current app for rollback",
        "ditto",
    )?;
    verify(&copy)?;
    kade_paths::install_private(&bundle.join("revision"), revision.as_str().as_bytes())?;
    Ok(())
}

fn verify(app: &Path) -> Result<()> {
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(app),
        "Verify the app signature",
        "codesign",
    )?;
    Ok(())
}

fn clear_git_environment(command: &mut Command) {
    for (key, _) in env::vars_os().filter(|(key, _)| key.as_encoded_bytes().starts_with(b"GIT_")) {
        command.env_remove(key);
    }
}

fn git(directory: &Path) -> Command {
    let mut git = Command::new("/usr/bin/git");
    clear_git_environment(&mut git);
    git.current_dir(directory)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("DEVELOPER_DIR")
        .env_remove("SDKROOT")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=15",
        ])
        .stdin(Stdio::null());
    git
}

fn run(command: &mut Command, operation: &str, tool: &str) -> Result<Vec<u8>> {
    let output = command
        .output()
        .with_context(|| format!("{operation}. Start {tool}"))?;
    command::succeeded(output.status, &output.stderr, operation, tool)?;
    Ok(output.stdout)
}
