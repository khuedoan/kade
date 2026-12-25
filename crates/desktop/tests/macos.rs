//! Check the standalone macOS application and its native terminal window.

#![cfg(target_os = "macos")]

#[cfg(feature = "frame-trace")]
#[path = "macos/delivery.rs"]
mod delivery;
#[cfg(feature = "frame-trace")]
#[path = "../src/ui_trace.rs"]
mod ui_trace;
#[cfg(feature = "frame-trace")]
#[path = "desktop-e2e/desktop/window.rs"]
mod window;

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

#[test]
fn standalone_desktop_has_the_kade_app_name() -> Result<()> {
    use anyhow::Context as _;

    let mut executable = Command::new("/usr/bin/otool")
        .args(["-X", "-P", env!("CARGO_BIN_EXE_kade-desktop")])
        .stdout(Stdio::piped())
        .spawn()?;

    let plist = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-", "-"])
        .stdin(
            executable
                .stdout
                .take()
                .context("Read the embedded app metadata")?,
        )
        .output()?;

    ensure!(
        executable.wait()?.success(),
        "Could not inspect kade-desktop"
    );
    ensure!(
        plist.status.success(),
        "Missing or invalid embedded Info.plist"
    );

    let metadata: Value = serde_json::from_slice(&plist.stdout)?;
    assert_eq!(metadata["CFBundleName"], "Kade");
    assert_eq!(metadata["CFBundleDisplayName"], "Kade");

    // A bundle ID makes GPUI enable UserNotifications, which aborts outside an app bundle.
    assert!(metadata.get("CFBundleIdentifier").is_none());
    assert!(metadata.get("OSAScriptingDefinition").is_none());

    Ok(())
}

fn mac_release() -> Result<TempDir> {
    let dir = tempfile::Builder::new().prefix("Kade release ").tempdir()?;
    let desktop = Path::new(env!("CARGO_BIN_EXE_kade-desktop"));
    fs::copy(desktop, dir.path().join("kade-desktop"))?;
    fs::copy(desktop.with_file_name("kade"), dir.path().join("kade"))?;

    package(dir.path(), "bundle-mac.sh")?;
    Ok(dir)
}

fn package(dir: &Path, script: &str) -> Result<()> {
    let result = Command::new("/bin/bash")
        .current_dir("../..")
        .arg(format!("crates/desktop/{script}"))
        .arg(dir)
        .output()?;

    ensure!(
        result.status.success(),
        "{script} failed. {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn mac_release_feed_requires_shortcuts_in_the_signed_bundle() -> Result<()> {
    let dir = mac_release()?;
    let app = dir.path().join("Kade.app");
    let metadata = app.join("Contents/Resources/Metadata.appintents");
    if metadata.exists() {
        fs::remove_dir_all(&metadata)?;
    }

    let sign = || -> Result<()> {
        ensure!(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app)
                .output()?
                .status
                .success(),
            "Could not sign the temporary app"
        );
        Ok(())
    };
    let verify = |feed: &str| {
        Command::new("/bin/bash")
            .current_dir("../..")
            .arg("crates/desktop/verify-mac.sh")
            .arg(&app)
            .arg(feed)
            .output()
    };

    sign()?;
    let local = verify("file:///tmp/kade-test-feed/")?;
    assert!(
        local.status.success(),
        "{}",
        String::from_utf8_lossy(&local.stderr)
    );
    let feed = "https://example.invalid/kade/";
    let release = verify(feed)?;
    assert!(!release.status.success());
    assert!(String::from_utf8_lossy(&release.stderr).contains("Missing App Intents metadata"));

    fs::create_dir(&metadata)?;
    fs::write(metadata.join("extract.actionsdata"), [])?;
    fs::write(metadata.join("version.json"), [])?;
    sign()?;
    let release = verify(feed)?;
    assert!(!release.status.success());
    assert!(String::from_utf8_lossy(&release.stderr).contains("empty App Intents metadata"));

    fs::write(metadata.join("extract.actionsdata"), r#"{"actions":{}}"#)?;
    fs::write(metadata.join("version.json"), r#"{"version":"test"}"#)?;
    sign()?;
    let release = verify(feed)?;
    assert!(!release.status.success());
    assert!(String::from_utf8_lossy(&release.stderr).contains("action GetKadeSessions"));

    Ok(())
}

#[test]
#[ignore = "requires macOS disk image services"]
fn mac_dmg_keeps_the_verified_image_when_a_resource_changes_after_signing() -> Result<()> {
    let dir = mac_release()?;
    package(dir.path(), "dmg-mac.sh")?;

    let image = dir.path().join("Kade.dmg");
    let original = fs::read(&image)?;
    ensure!(!original.is_empty(), "Missing disk image data");

    let license = dir
        .path()
        .join("Kade.app/Contents/Resources/Lucide-LICENSE");
    fs::write(license, "changed after signing")?;
    package(dir.path(), "dmg-mac.sh").expect_err("The app signature must cover its resources");
    ensure!(
        fs::read(image)? == original,
        "Replaced the working disk image"
    );
    Ok(())
}

#[test]
fn mac_app_only_uses_system_libraries_and_keeps_its_identity() -> Result<()> {
    let dir = mac_release()?;
    let app = dir.path().join("Kade.app");
    let stale = app.join("Contents/Resources/stale");
    fs::write(&stale, [])?;
    package(dir.path(), "bundle-mac.sh")?;
    assert!(!stale.exists());

    let info = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    ensure!(info.status.success(), "Cannot read the bundle metadata");

    let metadata: Value = serde_json::from_slice(&info.stdout)?;
    assert_eq!(metadata["CFBundleName"], "Kade");
    assert_eq!(metadata["CFBundleExecutable"], "Kade");
    assert_eq!(metadata["CFBundleIconFile"], "Kade.icns");
    for key in [
        "NSMicrophoneUsageDescription",
        "NSAppleEventsUsageDescription",
    ] {
        assert!(
            metadata[key]
                .as_str()
                .is_some_and(|reason| !reason.trim().is_empty()),
            "Missing privacy description for {key}"
        );
    }
    assert_eq!(
        metadata["CFBundleURLTypes"],
        json!([{
            "CFBundleURLName": "dev.kade",
            "CFBundleURLSchemes": ["kade"]
        }])
    );
    assert_eq!(
        metadata["CFBundleDocumentTypes"],
        json!([{
            "CFBundleTypeName": "Folder",
            "CFBundleTypeRole": "Viewer",
            "LSHandlerRank": "Alternate",
            "LSItemContentTypes": ["public.folder"]
        }])
    );
    let services = metadata["NSServices"].as_array().expect("Finder services");
    assert_eq!(services.len(), 2);
    for (message, label) in [
        ("newTabAtFolder", "New Kade Tab at Folder"),
        ("newSessionAtFolder", "New Kade Session at Folder"),
    ] {
        let service = services
            .iter()
            .find(|service| service["NSMessage"] == message)
            .expect("Service selector");
        assert_eq!(service["NSMenuItem"]["default"], label);
        assert_eq!(service["NSPortName"], "Kade");
        assert_eq!(service["NSSendFileTypes"], json!(["public.folder"]));
        assert_eq!(service["NSRequiredContext"], json!({}));
    }

    let resources = app.join("Contents/Resources");
    assert_eq!(metadata["NSAppleScriptEnabled"], true);
    assert_eq!(metadata["OSAScriptingDefinition"], "Kade.sdef");
    assert_eq!(
        fs::read(resources.join("Kade.sdef"))?,
        include_bytes!("../mac/Kade.sdef")
    );
    assert!(fs::read(resources.join("Kade.icns"))?.starts_with(b"icns"));
    assert_eq!(
        fs::read(resources.join("Lucide-LICENSE"))?,
        include_bytes!("../assets/Lucide-LICENSE"),
    );

    assert_eq!(metadata["CFBundleIdentifier"], "dev.kade");
    assert_eq!(
        metadata["CFBundleShortVersionString"],
        env!("CARGO_PKG_VERSION")
    );

    check_pdf_preview(&app.join("Contents/Helpers/KadePDF"))?;

    Ok(())
}

fn check_pdf_preview(helper: &Path) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("private copy");
    fs::write(&file, include_bytes!("desktop-e2e/two-pages.pdf"))?;

    let run = |args: &[&str]| {
        Command::new(helper)
            .env_clear()
            .args(args)
            .arg(&file)
            .output()
    };

    let count = run(&["count"])?;
    ensure!(count.status.success(), "Cannot open the test PDF");
    assert_eq!(count.stdout, b"Pages: 2\n", "Unexpected PDF page count");

    for (page, expected) in [("1", [255, 0, 0]), ("2", [0, 0, 255])] {
        let preview = run(&["page", page])?;
        ensure!(preview.status.success(), "Cannot render PDF page {page}");

        let image = image::load_from_memory_with_format(&preview.stdout, image::ImageFormat::Png)?;
        let pixels = image.into_rgb8();
        assert_eq!(pixels.dimensions(), (1600, 1600), "Wrong page scale");

        for (x, y) in [(1, 1), (800, 800), (1598, 1598)] {
            assert_eq!(pixels.get_pixel(x, y).0, expected, "Page {page} at {x},{y}");
        }
    }

    for page in ["0", "3"] {
        ensure!(
            !run(&["page", page])?.status.success(),
            "Accepted invalid page {page}"
        );
    }

    fs::write(&file, b"%PDF-invalid")?;
    ensure!(!run(&["count"])?.status.success(), "Accepted a corrupt PDF");

    Ok(())
}
