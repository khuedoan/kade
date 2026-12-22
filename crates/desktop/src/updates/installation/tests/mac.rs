use super::{Installation, Path, PathBuf, RunningPair, executable, symlink};
use crate::updates::Channel;
use crate::updates::installation::{ChannelRelease, Package};
use crate::updates::source::mac::MacCandidate;
use anyhow::{Context as _, Result, ensure};
use std::fs;
use std::io::Write as _;
use std::process::Command;
use url::Url;

pub(in crate::updates) struct MacFixture {
    _temp: tempfile::TempDir,
    pub(in crate::updates) root: PathBuf,
    pub(in crate::updates) installation: Installation,
    pub(in crate::updates) repository: Url,
    pub(in crate::updates) next: String,
    source: PathBuf,
    log: PathBuf,
}

impl MacFixture {
    pub(in crate::updates) fn try_new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let root = base.join("private install");
        let source = base.join("Git repository");
        let log = base.join("builds");
        fs::create_dir(&source)?;
        fs::write(&log, "")?;
        git(&source, &["init", "--quiet", "--template=", "-b", "stable"])?;
        fs::write(source.join("justfile"), FIXTURE_RECIPE)?;
        fs::write(source.join("build-log"), log.as_os_str().as_encoded_bytes())?;
        fs::write(source.join("label"), "first")?;
        git(&source, &["add", "."])?;
        git(&source, &["commit", "--quiet", "-m", "First fixture"])?;
        let first = git(&source, &["rev-parse", "HEAD"])?;
        git(&source, &["checkout", "--quiet", "-b", "preview"])?;
        fs::write(source.join("label"), "second")?;
        git(&source, &["commit", "--quiet", "-am", "Second fixture"])?;
        git(&source, &["tag", "-a", "next", "-m", "Next fixture"])?;
        let next = git(&source, &["rev-parse", "HEAD"])?;
        fs::write(source.join("fail"), [])?;
        git(&source, &["add", "fail"])?;
        git(&source, &["commit", "--quiet", "-m", "Fail the build"])?;
        git(&source, &["branch", "broken"])?;

        let initial = root.join("generations/initial");
        let bundle = initial.join("bundle");
        let desktop = bundle.join("Kade.app/Contents/MacOS/Kade");
        let cli = bundle.join("Kade.app/Contents/Helpers/kade");
        kade_paths::private_directory(&bundle)?;
        executable(&desktop, "desktop first\n")?;
        executable(&cli, "cli first\n")?;
        kade_paths::install_private(&bundle.join("revision"), first.as_bytes())?;
        symlink(&bundle, initial.join("release"))?;
        symlink(&initial, root.join("current"))?;
        let repository = Url::from_file_path(&source).expect("absolute Git fixture path");
        kade_paths::replace_private(&root.join("channels.json"), |file| {
            write!(
                file,
                r#"{{"repository":"{repository}","stable":"stable","preview":"refs/tags/next","snapshot":"broken"}}"#,
            )
        })?;
        let running = RunningPair::resolve(&desktop)?;
        let installation = Installation::open(&root, None, &running)?;
        Ok(Self {
            _temp: temp,
            root,
            installation,
            repository,
            next,
            source,
            log,
        })
    }

    pub(in crate::updates) fn move_tag(&self) -> Result<()> {
        git(&self.source, &["tag", "-f", "next", "stable"])?;
        Ok(())
    }

    pub(in crate::updates) fn go_offline(&self) -> Result<()> {
        fs::rename(&self.source, self.source.with_extension("offline"))?;
        Ok(())
    }

    pub(in crate::updates) fn builds(&self) -> Result<Vec<String>> {
        Ok(fs::read_to_string(&self.log)?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    pub(in crate::updates) fn selected(&self, label: &str) -> Result<()> {
        let contents = self.root.join("current/release/Kade.app/Contents");
        for (path, role) in [("MacOS/Kade", "desktop"), ("Helpers/kade", "cli")] {
            assert!(
                fs::read_to_string(contents.join(path))?.ends_with(&format!("{role} {label}\n")),
                "expected {role} {label}"
            );
        }
        Ok(())
    }
}

fn git(repository: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("/usr/bin/git")
        .current_dir(repository)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .context("Start fixture Git")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
}

const FIXTURE_RECIPE: &str = r#"
mac:
    #!/bin/sh
    set -eu
    /usr/bin/git rev-parse HEAD >> "$(cat build-log)"
    if [ -f fail ]; then echo "Fixture build failed" >&2; exit 1; fi
    app="$CARGO_TARGET_DIR/release/Kade.app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources"
    /usr/bin/git rev-parse HEAD > "$app/Contents/Resources/kade-revision"
    printf '#!/bin/sh\nexit 0\n# desktop %s\n' "$(cat label)" > "$app/Contents/MacOS/Kade"
    printf '#!/bin/sh\nexit 0\n# cli %s\n' "$(cat label)" > "$app/Contents/Helpers/kade"
    chmod 755 "$app/Contents/MacOS/Kade" "$app/Contents/Helpers/kade"
    printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' '<plist version="1.0"><dict><key>CFBundleExecutable</key><string>Kade</string><key>CFBundleIdentifier</key><string>dev.kade</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>' > "$app/Contents/Info.plist"
    /usr/bin/codesign --sign - "$app/Contents/Helpers/kade"
    /usr/bin/codesign --sign - "$app"
"#;

fn build_app(fixture: &MacFixture) -> Result<RunningPair> {
    let path = fixture.root.join("Applications");
    MacCandidate::resolve(&fixture.root, Channel::Stable)?
        .context("Original build")?
        .build(&path)?;
    RunningPair::resolve(&path.join("Kade.app/Contents/MacOS/Kade")).map_err(Into::into)
}

#[test]
fn a_signed_package_opens_the_selected_pair_and_rolls_back_offline() -> Result<()> {
    let fixture = MacFixture::try_new()?;
    let pair = build_app(&fixture)?;
    let detect = || Package::detect(&pair, &fixture.root)?.context("Recognize the signed bundle");
    let package = detect()?;
    assert!(package.selected()?.is_none());
    assert!(!fixture.root.join("updates").exists());
    let installation = package.enable()?;
    let first_generation = fs::read_link(installation.root.join("current"))?;
    let repeated = detect()?.enable()?;
    assert_eq!(
        first_generation,
        fs::read_link(repeated.root.join("current"))?
    );
    assert!(detect()?.selected()?.is_none());
    assert!(!installation.local_status()?.reopen);

    let local_channels = fs::read(fixture.root.join("channels.json"))?;
    kade_paths::replace_private(&installation.root.join("channels.json"), |file| {
        file.write_all(&local_channels)
    })?;
    let ChannelRelease::Available(offer) = installation.check(Channel::Preview)?.channel? else {
        anyhow::bail!("Expected a preview from the fixture repository");
    };
    installation.apply(&offer)?;
    let mut command = detect()?
        .selected()?
        .context("Launch the confirmed update")?;
    let active = RunningPair::resolve(Path::new(command.get_program()))?;
    assert!(command.status()?.success());
    assert!(fs::read_to_string(active.desktop())?.ends_with("desktop second\n"));
    assert!(fs::read_to_string(active.cli())?.ends_with("cli second\n"));
    assert!(fs::read_to_string(pair.desktop())?.ends_with("desktop first\n"));
    assert!(fs::read_to_string(pair.cli())?.ends_with("cli first\n"));

    fixture.go_offline()?;
    let selected = Installation::open(&installation.root, None, &active)?;
    let previous = selected
        .local_status()?
        .rollback?
        .context("Offline rollback")?;
    selected.apply(&previous)?;
    assert!(detect()?.selected()?.is_none());
    assert!(selected.local_status()?.reopen);
    Ok(())
}

#[test]
fn setup_rejects_a_changed_app_and_keeps_the_original_path() -> Result<()> {
    let fixture = MacFixture::try_new()?;
    let pair = build_app(&fixture)?;
    let package = Package::detect(&pair, &fixture.root)?.context("Recognize package")?;
    let original = fs::read(pair.desktop())?;
    fs::write(pair.cli(), b"unexpected edit")?;
    assert!(package.clone().enable().is_err());
    assert!(package.selected()?.is_none());
    assert_eq!(fs::read(pair.desktop())?, original);
    assert_eq!(fs::read(pair.cli())?, b"unexpected edit");
    Ok(())
}
