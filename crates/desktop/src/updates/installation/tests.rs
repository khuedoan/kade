pub(in crate::updates) mod prebuilt;

use super::{
    Change, ChannelRelease, Installation, Layout, Offer, Path, PathBuf, Source, Target, symlink,
};
use crate::running_pair::RunningPair;
use crate::updates::Channel;
use anyhow::{Context as _, Result};
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

pub(in crate::updates) struct Fixture {
    _temp: tempfile::TempDir,
    pub(in crate::updates) root: PathBuf,
    pub(in crate::updates) installation: Installation,
    pub(in crate::updates) original: PathBuf,
    pub(in crate::updates) next: PathBuf,
    running: RunningPair,
    catalog: PathBuf,
    layout: Layout,
}

impl Fixture {
    pub(in crate::updates) fn bundle() -> Result<Self> {
        Self::try_new(Layout::Bundle)
    }

    fn try_new(layout: Layout) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let root = base.join("install");
        let catalog = base.join("catalog");
        let store = base.join("store");
        let initial = root.join("generations/initial");
        kade_paths::private_directory(&root)?;
        kade_paths::private_directory(&root.join("generations"))?;
        kade_paths::private_directory(&initial)?;
        fs::create_dir_all(catalog.join("releases"))?;
        fs::create_dir(&store)?;

        let make_release =
            |digit: char, label: &str| make_release(layout, &catalog, &store, digit, label);
        let original = make_release('0', "build-a")?;
        let next = make_release('1', "build-b")?;
        symlink(&original, initial.join("release"))?;
        symlink(&initial, root.join("current"))?;
        symlink(&original, catalog.join("stable"))?;
        symlink(&next, catalog.join("preview"))?;

        let administrator = fs::metadata(&base)?.uid();
        let running = RunningPair::resolve(&original.join(executables(layout).0))?;
        let installation = Installation::open_with(
            &root,
            Source::Catalog(catalog.clone()),
            &running,
            layout,
            &store,
            administrator,
        )?;
        Ok(Self {
            _temp: temp,
            root,
            installation,
            original,
            next,
            running,
            catalog,
            layout,
        })
    }

    fn open_pair(&self, running: &RunningPair) -> Result<Installation> {
        Installation::open_with(
            &self.root,
            Source::Catalog(self.catalog.clone()),
            running,
            self.layout,
            &self.installation.store,
            fs::metadata(&self.catalog)?.uid(),
        )
    }

    pub(in crate::updates) fn selected(&self, label: &str) -> Result<()> {
        let release = self.root.join("current/release");
        let (desktop, cli) = executables(self.layout);
        assert_eq!(
            fs::read_to_string(release.join(desktop))?,
            format!("desktop {label}")
        );
        assert_eq!(
            fs::read_to_string(release.join(cli))?,
            format!("cli {label}")
        );
        Ok(())
    }

    pub(in crate::updates) fn set_channel(&self, channel: Channel, path: &Path) -> Result<()> {
        let link = self.catalog.join(channel.file_name());
        if link.is_symlink() {
            fs::remove_file(&link)?;
        }
        symlink(path, &link)?;
        Ok(())
    }
}

fn executables(layout: Layout) -> (&'static str, &'static str) {
    match layout {
        Layout::Bundle => (
            "Kade.app/Contents/MacOS/Kade",
            "Kade.app/Contents/Helpers/kade",
        ),
        Layout::Nix => ("bin/.kade-desktop-wrapped", "bin/kade"),
        Layout::Portable => ("bin/kade-desktop", "bin/kade"),
    }
}

fn make_release(
    layout: Layout,
    catalog: &Path,
    store: &Path,
    digit: char,
    label: &str,
) -> Result<PathBuf> {
    let (desktop, cli) = executables(layout);
    let package = match layout {
        Layout::Bundle | Layout::Portable => catalog.join("releases").join(label),
        Layout::Nix => store.join(format!(
            "{}-kade-desktop-0.1.0",
            digit.to_string().repeat(32)
        )),
    };
    executable(&package.join(desktop), &format!("desktop {label}"))?;
    if matches!(layout, Layout::Nix) {
        let cli_path = store
            .join(format!("{}-kade-cli-0.1.0", digit.to_string().repeat(32)))
            .join(cli);
        executable(&cli_path, &format!("cli {label}"))?;
        write_source_id(&package, label)?;
        write_source_id(cli_path.ancestors().nth(2).context("CLI package")?, label)?;
        executable(
            &package.join("bin/kade-desktop"),
            &format!("wrapper {label}"),
        )?;
        symlink(&cli_path, package.join(cli))?;
    } else {
        executable(&package.join(cli), &format!("cli {label}"))?;
    }
    Ok(package)
}

fn executable(path: &Path, contents: &str) -> Result<()> {
    fs::create_dir_all(path.parent().context("fixture binary directory")?)?;
    fs::write(path, contents)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn write_source_id(package: &Path, source: &str) -> Result<()> {
    let directory = package.join("lib/kade");
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("revision"), source)?;
    Ok(())
}

fn available(check: ChannelRelease) -> Result<Offer> {
    let ChannelRelease::Available(offer) = check else {
        anyhow::bail!("Expected an available release");
    };
    Ok(offer)
}

#[test]
fn installs_and_rolls_back_both_packaged_programs() -> Result<()> {
    for layout in [Layout::Bundle, Layout::Nix] {
        let fixture = Fixture::try_new(layout)?;
        let installation = &fixture.installation;
        fixture.selected("build-a")?;
        let status = installation.check(Channel::Stable)?;
        assert!(matches!(status.channel?, ChannelRelease::Current));
        assert!(status.rollback?.is_none());
        assert!(!status.reopen);
        assert!(matches!(
            installation.check(Channel::Snapshot)?.channel?,
            ChannelRelease::Empty
        ));

        let offer = available(installation.check(Channel::Preview)?.channel?)?;
        assert!(matches!(&offer.target, Target::Local(release) if release.path() == fixture.next));
        assert_eq!(offer.change, Change::Install(Channel::Preview));
        fixture.selected("build-a")?;
        installation.apply(&offer)?;
        fixture.selected("build-b")?;
        assert_eq!(fs::read_to_string(fixture.running.cli())?, "cli build-a");
        installation
            .apply(&offer)
            .expect_err("reject an invalid update");
        assert_eq!(fs::read_dir(fixture.root.join("generations"))?.count(), 2);

        let status = installation.check(Channel::Preview)?;
        assert!(status.reopen);
        let reopened = RunningPair::resolve(&fixture.next.join(executables(layout).0))?;
        let reopened_installation = fixture.open_pair(&reopened)?;
        assert!(!reopened_installation.local_status()?.reopen);
        assert_eq!(fs::read_to_string(reopened.cli())?, "cli build-b");
        let rollback = status.rollback?.context("previous build")?;
        assert!(
            matches!(&rollback.target, Target::Local(release) if release.path() == fixture.original)
        );
        reopened_installation.apply(&rollback)?;
        fixture.selected("build-a")?;
        assert!(reopened_installation.local_status()?.reopen);
        assert_eq!(fs::read_to_string(reopened.cli())?, "cli build-b");
        assert!(!installation.check(Channel::Preview)?.reopen);
        installation
            .apply(&rollback)
            .expect_err("reject an invalid rollback");
        assert_eq!(fs::read_dir(fixture.root.join("generations"))?.count(), 3);
    }
    Ok(())
}

#[test]
fn nix_wrapper_and_wrapped_desktop_use_the_same_packaged_cli() -> Result<()> {
    let fixture = Fixture::try_new(Layout::Nix)?;
    let wrapper = RunningPair::resolve(&fixture.original.join("bin/kade-desktop"))?;
    assert_eq!(wrapper.cli(), fixture.running.cli());
    assert!(!fixture.open_pair(&wrapper)?.local_status()?.reopen);
    Ok(())
}

#[test]
fn rejects_a_running_pair_that_differs_from_the_packaged_pair() -> Result<()> {
    let fixture = Fixture::try_new(Layout::Nix)?;
    let next_cli = fs::read_link(fixture.next.join("bin/kade"))?;
    let next_package = next_cli.ancestors().nth(2).context("CLI package")?;
    write_source_id(next_package, "build-a")?;
    let original_link = fixture.original.join("bin/kade");
    fs::remove_file(&original_link)?;
    symlink(&next_cli, original_link)?;

    let Err(error) = fixture.open_pair(&fixture.running) else {
        anyhow::bail!("Expected the running pair to be rejected");
    };
    assert_eq!(
        error.to_string(),
        "Use the CLI paired with the running desktop"
    );
    assert_eq!(fs::read_to_string(fixture.running.cli())?, "cli build-a");
    Ok(())
}

#[test]
fn catalog_rejects_a_pair_with_different_source_ids() -> Result<()> {
    let fixture = Fixture::try_new(Layout::Nix)?;
    let cli = fs::read_link(fixture.next.join("bin/kade"))?;
    let cli = cli.ancestors().nth(2).context("CLI package")?;
    write_source_id(&fixture.next, "source-b")?;
    write_source_id(cli, "source-a")?;

    let check = fixture.installation.check(Channel::Preview)?;
    let Err(error) = check.channel else {
        anyhow::bail!("Expected the same-version Nix pair to be rejected");
    };
    assert!(format!("{error:#}").contains("different source revisions"));
    fixture.selected("build-a")
}

#[test]
fn rejects_outside_packages_changed_offers_and_missing_previous_binaries() -> Result<()> {
    let fixture = Fixture::bundle()?;
    let installation = &fixture.installation;
    let preview = Channel::Preview;
    let offer = available(installation.check(preview)?.channel?)?;

    let outside = fixture.root.join("outside");
    fixture.set_channel(preview, &outside)?;
    assert!(installation.check(preview)?.channel.is_err());
    installation
        .apply(&offer)
        .expect_err("reject an invalid update");
    fixture.selected("build-a")?;
    fixture.set_channel(preview, &fixture.original)?;
    installation
        .apply(&offer)
        .expect_err("reject an invalid update");
    fixture.selected("build-a")?;

    fixture.set_channel(preview, &fixture.next)?;
    let lock = kade_paths::lock(&fixture.root.join("update.lock"))?;
    installation
        .apply(&offer)
        .expect_err("reject an invalid update");
    fixture.selected("build-a")?;
    drop(lock);
    installation.apply(&offer)?;
    fixture.selected("build-b")?;

    let rollback = installation
        .check(preview)?
        .rollback?
        .context("previous build")?;
    fs::remove_file(fixture.original.join(executables(fixture.layout).1))?;
    let check = installation.check(preview)?;
    assert!(matches!(check.channel?, ChannelRelease::Current));
    let failure = check
        .rollback
        .expect_err("Missing CLI must disable rollback");
    assert_eq!(failure.to_string(), "Invalid previous release");
    installation
        .apply(&rollback)
        .expect_err("reject an invalid rollback");
    fixture.selected("build-b")?;
    assert_eq!(fs::read_dir(fixture.root.join("generations"))?.count(), 2);
    Ok(())
}

#[test]
fn rejects_writable_or_unpaired_release_files() -> Result<()> {
    for layout in [Layout::Bundle, Layout::Nix] {
        let fixture = Fixture::try_new(layout)?;
        let installation = &fixture.installation;
        let preview = Channel::Preview;
        let offer = available(installation.check(preview)?.channel?)?;
        let cli = fixture.next.join(executables(layout).1);
        if matches!(layout, Layout::Nix) {
            fs::remove_file(&cli)?;
            symlink(fixture.original.join(executables(layout).1), &cli)?;
        } else {
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o775))?;
        }
        if matches!(layout, Layout::Bundle) {
            assert!(installation.check(preview)?.channel.is_err());
        }
        installation
            .apply(&offer)
            .expect_err("reject an invalid update");
        fixture.selected("build-a")?;
    }
    Ok(())
}

#[test]
fn rejects_launch_via_a_moving_installation_link() -> Result<()> {
    let fixture = Fixture::bundle()?;
    let executable = fixture
        .root
        .join("current/release")
        .join(executables(fixture.layout).0);
    let running = RunningPair::resolve(&executable)?;
    let result = fixture.open_pair(&running);
    assert!(result.is_err());
    Ok(())
}

#[cfg(feature = "visual-tests")]
mod personal;

#[cfg(feature = "visual-tests")]
pub(in crate::updates) use personal::{NEW_REVISION, PersonalFixture};

#[cfg(all(target_os = "macos", feature = "visual-tests"))]
pub(in crate::updates) mod mac;
