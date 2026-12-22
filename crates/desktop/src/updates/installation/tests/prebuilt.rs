use super::super::{ChannelRelease, Delivery, Layout, Package};
use super::executables;
use crate::running_pair::RunningPair;
use anyhow::{Context as _, Result};
use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer as _, SigningKey};
use kade_release::{Architecture, Channel, Digest, Feed, Package as Artifact, Target};
use std::env::consts::ARCH;
use std::fs::{self, File, Permissions};
use std::io::Read as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use url::Url;

pub(in crate::updates) struct Fixture {
    root: PathBuf,
    url: Url,
    target: Target,
    layout: Layout,
    key: SigningKey,
}

impl Fixture {
    pub(in crate::updates) fn try_new(root: PathBuf) -> Result<Self> {
        let feed = root.join("feed");
        fs::create_dir_all(feed.join("artifacts"))?;
        fs::create_dir_all(feed.join("stable"))?;
        let url =
            Url::from_directory_path(feed).map_err(|()| anyhow::anyhow!("Invalid test feed"))?;
        let mut secret = [0; 32];
        File::open("/dev/urandom")?.read_exact(&mut secret)?;
        Ok(Self {
            root,
            url,
            target: Target::desktop()?,
            layout: Layout::prebuilt()?,
            key: SigningKey::from_bytes(&secret),
        })
    }

    pub(in crate::updates) fn package(&self, original: &Path) -> Result<Package> {
        let public = HEXLOWER.encode(self.key.verifying_key().as_bytes());
        let feed = Feed::pinned(self.url.as_str(), &public, "1".parse()?)?;
        let (desktop, _) = executables(self.layout);
        let running = RunningPair::resolve(&original.join(desktop))?;
        Package::prebuilt(&running, &self.root.join("state"), feed)?
            .context("Expected a signed desktop package")
    }

    fn channel(&self) -> PathBuf {
        self.root.join(format!("feed/stable/{}.json", self.target))
    }

    pub(in crate::updates) fn release(&self, sequence: &str) -> Result<(PathBuf, PathBuf)> {
        let pair = self.root.join(sequence);
        let (desktop, cli) = executables(self.layout);
        let cpu: Architecture = ARCH.parse()?;
        fixture_executable(
            &pair.join(desktop),
            self.target,
            cpu,
            format!("desktop {sequence}").as_bytes(),
        )?;
        fixture_executable(
            &pair.join(cli),
            self.target,
            cpu,
            format!("cli {sequence}").as_bytes(),
        )?;

        let temporary = self.root.join(format!("artifact-{sequence}"));
        let output = File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&temporary)?;
        let package = Artifact::prepare(
            self.url.as_str(),
            Channel::Stable,
            self.target,
            sequence.parse()?,
            format!("0.1.{sequence}").parse()?,
            &pair,
            &output,
        )?;
        let artifact = self
            .root
            .join("feed/artifacts")
            .join(package.artifact_name());
        fs::rename(temporary, &artifact)?;
        let mut payload = Vec::new();
        package.write(&mut payload)?;
        let signature = self.key.sign(&payload);
        let envelope = serde_json::to_vec(&serde_json::json!({
            "payload": String::from_utf8(payload)?,
            "signature": HEXLOWER.encode(&signature.to_bytes()),
        }))?;
        let history = self.root.join(format!("feed/releases/{sequence}"));
        fs::create_dir_all(&history)?;
        fs::write(history.join(format!("{}.json", self.target)), &envelope)?;
        fs::write(self.channel(), envelope)?;
        Ok((pair, artifact))
    }
}

fn fixture_executable(
    path: &Path,
    target: Target,
    cpu: Architecture,
    payload: &[u8],
) -> Result<()> {
    fs::create_dir_all(path.parent().context("Fixture executable parent")?)?;
    let mut bytes = vec![0; 64];
    if matches!(target, Target::MacDesktop(_)) {
        bytes[..4].copy_from_slice(b"\xcf\xfa\xed\xfe");
        let machine: u32 = match cpu {
            Architecture::X86_64 => 0x0100_0007,
            Architecture::Aarch64 => 0x0100_000c,
        };
        bytes[4..8].copy_from_slice(&machine.to_le_bytes());
        bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
    } else {
        bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        bytes[16] = 2;
        let machine: u16 = match cpu {
            Architecture::X86_64 => 62,
            Architecture::Aarch64 => 183,
        };
        bytes[18..20].copy_from_slice(&machine.to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    fs::write(path, bytes)?;
    fs::set_permissions(path, Permissions::from_mode(0o755))?;
    Ok(())
}

#[test]
fn approves_an_exact_desktop_pair_and_restores_the_signed_seed_offline() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let fixture = Fixture::try_new(temp.path().canonicalize()?)?;
    let (original, _) = fixture.release("1")?;
    let (next, artifact) = fixture.release("3")?;
    let record = fs::read(fixture.channel())?;
    let (desktop, cli) = executables(fixture.layout);
    let package = fixture.package(&original)?;
    let Delivery::Installed(installation) = package.clone().delivery()? else {
        anyhow::bail!("The signed package should check without a setup step");
    };
    let ChannelRelease::Available(offer) = installation.check(Channel::Stable)?.channel? else {
        anyhow::bail!("Expected the signed update");
    };
    assert_eq!(installation.cli_path(), original.join(cli));
    assert!(
        package.selected()?.is_none(),
        "check cannot switch the pair"
    );

    fs::write(fixture.channel(), b"changed offer")?;
    assert!(
        installation.apply(&offer).is_err(),
        "reject a changed channel during consent"
    );
    assert!(
        package.selected()?.is_none(),
        "a rejected offer changed the pair"
    );

    fs::write(fixture.channel(), &record)?;
    let archive = fs::read(&artifact)?;
    fs::write(&artifact, [0; 128])?;
    assert!(
        installation.apply(&offer).is_err(),
        "reject a changed artifact"
    );
    assert!(
        package.selected()?.is_none(),
        "a rejected artifact changed the pair"
    );

    fs::write(&artifact, archive)?;
    installation.apply(&offer)?;
    let command = package.selected()?.context("Expected a selected desktop")?;
    assert_eq!(
        fs::read(command.get_program())?,
        fs::read(next.join(desktop))?
    );
    assert_eq!(
        fs::read(installation.cli_path())?,
        fs::read(next.join(cli))?
    );

    fixture.release("2")?;
    assert!(
        matches!(
            installation.check(Channel::Stable)?.channel?,
            ChannelRelease::Older
        ),
        "a signed older release must not be an update"
    );
    fs::rename(fixture.root.join("feed"), fixture.root.join("offline"))?;
    let rollback = installation
        .local_status()?
        .rollback?
        .context("Expected offline rollback")?;
    installation.apply(&rollback)?;
    assert!(
        package.selected()?.is_none(),
        "rollback did not select the original package"
    );
    assert_eq!(
        fs::read(installation.cli_path())?,
        fs::read(original.join(cli))?
    );

    fs::rename(fixture.root.join("offline"), fixture.root.join("feed"))?;
    assert!(
        matches!(
            installation.check(Channel::Stable)?.channel?,
            ChannelRelease::Older
        ),
        "the saved newer release must still block an older channel after rollback"
    );
    fs::rename(fixture.root.join("feed"), fixture.root.join("offline"))?;

    let saved = installation
        .local_status()?
        .rollback?
        .context("Expected saved newer pair")?;
    let selected_pair = Path::new(command.get_program())
        .ancestors()
        .nth(if cfg!(target_os = "macos") { 4 } else { 2 })
        .context("Locate the saved pair")?;
    fs::write(selected_pair.join(cli), b"changed after installation")?;
    assert!(
        installation.apply(&saved).is_err(),
        "reject a changed offline pair"
    );
    assert!(
        package.selected()?.is_none(),
        "failed rollback changed the pair"
    );
    Ok(())
}

#[test]
fn keeps_the_selected_pair_when_the_state_path_has_an_alias() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let fixture = Fixture::try_new(temp.path().canonicalize()?)?;
    let (original, _) = fixture.release("1")?;
    fixture.release("2")?;
    let state = fixture.root.join("real-state");
    fs::create_dir(&state)?;
    symlink(&state, fixture.root.join("state"))?;
    let package = fixture.package(&original)?;
    let Delivery::Installed(installation) = package.clone().delivery()? else {
        anyhow::bail!("Expected a signed installation");
    };
    let ChannelRelease::Available(offer) = installation.check(Channel::Stable)?.channel? else {
        anyhow::bail!("Expected a new pair");
    };
    installation.apply(&offer)?;
    assert!(package.selected()?.is_some());
    let saved = installation
        .local_status()?
        .rollback?
        .context("Find the original pair")?;
    installation.apply(&saved)?;
    assert!(package.selected()?.is_none());
    Ok(())
}

#[test]
#[ignore = "requires two local signed packages from just test-release"]
fn switches_packaged_releases() -> Result<()> {
    let feed = Feed::packaged()?.context("Build with the local test feed")?;
    let directory = feed
        .url()
        .to_file_path()
        .ok()
        .context("Use a local file feed")?;
    let root = directory.parent().context("Find the packaged releases")?;
    let (desktop, cli) = executables(Layout::prebuilt()?);
    let first = root.join("1");
    let second = root.join("2");
    let running = RunningPair::resolve(&first.join(desktop))?;
    let state = tempfile::tempdir()?;
    let package = Package::detect(&running, state.path())?.context("Detect the first package")?;
    let Delivery::Installed(installation) = package.clone().delivery()? else {
        anyhow::bail!("The packaged desktop has no update channel");
    };
    let ChannelRelease::Available(offer) = installation.check(Channel::Stable)?.channel? else {
        anyhow::bail!("The stable channel did not offer the second package");
    };
    assert!(package.selected()?.is_none());
    installation.apply(&offer)?;
    let selected = package.selected()?.context("Select the second package")?;
    let digest = |path: &Path| Digest::read(File::open(path)?);
    for (path, relative) in [
        (PathBuf::from(selected.get_program()), desktop),
        (installation.cli_path(), cli),
    ] {
        let actual = digest(&path)?;
        assert_eq!(actual, digest(&second.join(relative))?);
        assert_ne!(actual, digest(&first.join(relative))?);
    }
    let rollback = installation
        .local_status()?
        .rollback?
        .context("Find the previous package")?;
    installation.apply(&rollback)?;
    assert!(package.selected()?.is_none());
    assert_eq!(digest(&installation.cli_path())?, digest(&first.join(cli))?);
    Ok(())
}
