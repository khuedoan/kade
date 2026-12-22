//! Test a personal installation with a disposable store and an isolated Nix command.

use super::{Fixture, Installation, Layout, Source, available, executable, write_source_id};
use crate::updates::Channel;
use crate::updates::installation::Package;
use crate::updates::source::Nix;
use anyhow::{Context as _, Result};
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::path::{Path, PathBuf};

const INITIAL_REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(in crate::updates) const NEW_REVISION: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER_REVISION: &str = "cccccccccccccccccccccccccccccccccccccccc";

pub(in crate::updates) struct PersonalFixture {
    pub(in crate::updates) pair: Fixture,
    control: PathBuf,
}

impl PersonalFixture {
    pub(in crate::updates) fn try_new() -> Result<Self> {
        let mut pair = Fixture::try_new(Layout::Nix)?;
        let control = pair.root.join("tool");
        let nix = control.join("nix");
        let store = pair.installation.store.clone();
        executable(&nix, include_str!("nix.sh"))?;
        fs::write(
            control.join("next"),
            pair.next.as_os_str().as_encoded_bytes(),
        )?;
        fs::write(control.join("channel"), NEW_REVISION)?;
        kade_paths::replace_private(&pair.root.join("channels.json"), |file| {
            file.write_all(br#"{"repository":"https://example.invalid/kade.git","stable":"main","preview":"next","snapshot":"old"}"#)
        })?;
        write_revision(&pair.original, INITIAL_REVISION)?;
        write_revision(&pair.next, NEW_REVISION)?;
        fs::rename(&pair.next, control.join("unbuilt"))?;

        pair.installation = Installation::open_with(
            &pair.root,
            Source::Nix(Nix::fixture(&nix)),
            &pair.running,
            Layout::Nix,
            &store,
            fs::metadata(&store)?.uid(),
        )?;
        Ok(Self { pair, control })
    }

    pub(in crate::updates) fn package(&self) -> Result<Package> {
        let installed = &self.pair.installation;
        Package::nix(
            &self.pair.running,
            &self.pair.root,
            &installed.store,
            installed.administrator,
            Nix::fixture(&self.control.join("nix")),
        )?
        .context("Recognize the installed Nix package")
    }

    pub(in crate::updates) fn move_channel(&self) -> Result<()> {
        fs::write(self.control.join("channel"), OTHER_REVISION)?;
        Ok(())
    }

    pub(in crate::updates) fn use_cached_result(&self) -> Result<()> {
        fs::write(self.control.join("cached"), [])?;
        Ok(())
    }

    pub(in crate::updates) fn fail_checks(&self) -> Result<()> {
        fs::write(self.control.join("offline"), [])?;
        Ok(())
    }

    pub(in crate::updates) fn fail_builds(&self) -> Result<()> {
        fs::write(self.control.join("failed-build"), [])?;
        Ok(())
    }

    pub(in crate::updates) fn commands(&self) -> Result<String> {
        let path = self.control.join("log");
        if path.exists() {
            Ok(fs::read_to_string(path)?)
        } else {
            Ok(String::new())
        }
    }
}

fn write_revision(desktop: &Path, revision: &str) -> Result<()> {
    let cli = fs::read_link(desktop.join("bin/kade"))?;
    let cli = cli.ancestors().nth(2).context("CLI package")?;
    for package in [desktop, cli] {
        write_source_id(package, revision)?;
    }
    Ok(())
}

#[test]
fn package_setup_can_resume_without_overwriting_different_channels() -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let root = fixture.pair.root.join("updates").join(INITIAL_REVISION);
    let channels = root.join("channels.json");
    fixture.fail_builds()?;
    assert!(fixture.package()?.enable().is_err());
    assert!(fixture.package()?.selected()?.is_none());
    assert!(!root.join("current").try_exists()?);
    let configuration = fs::read(&channels)?;
    fs::remove_file(fixture.control.join("failed-build"))?;
    let different = br#"{"repository":"https://example.invalid/different.git"}"#;
    kade_paths::replace_private(&channels, |file| file.write_all(different))?;
    assert!(fixture.package()?.enable().is_err());
    assert_eq!(fs::read(&channels)?, different);
    kade_paths::replace_private(&channels, |file| file.write_all(&configuration))?;
    let installed = fixture.package()?.enable()?;
    assert_eq!(fs::read_to_string(installed.cli_path())?, "cli build-a");
    assert_eq!(fs::read_dir(root.join("generations"))?.count(), 1);
    Ok(())
}

#[test]
fn a_package_never_relaunches_a_release_selected_by_another_launcher() -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let installed = fixture.package()?.enable()?;
    let origin = installed.root.join("origin");
    let current = fs::read_link(installed.root.join("current"))?;
    fs::remove_file(&origin)?;
    symlink(fixture.pair.root.join("other"), &origin)?;
    let error = fixture.package()?.selected().unwrap_err();
    assert!(error.to_string().contains("another package"));
    assert!(fixture.package()?.enable().is_err());
    assert_eq!(fs::read_link(installed.root.join("current"))?, current);
    Ok(())
}

#[test]
fn rejects_a_built_pair_with_different_revisions() -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let cli = fs::read_link(fixture.control.join("unbuilt/bin/kade"))?;
    let cli_package = cli.ancestors().nth(2).context("CLI package")?;
    fs::write(cli_package.join("lib/kade/revision"), OTHER_REVISION)?;
    let installation = &fixture.pair.installation;
    let offer = available(installation.check(Channel::Preview)?.channel?)?;

    let error = installation
        .apply(&offer)
        .expect_err("reject different source revisions");
    assert!(
        format!("{error:#}").contains("different source revisions"),
        "{error:#}"
    );
    fixture.pair.selected("build-a")?;
    assert_eq!(
        fs::read_dir(fixture.pair.root.join("generations"))?.count(),
        1,
        "failed validation leaves only the current generation"
    );
    Ok(())
}
