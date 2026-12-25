//! Run the pinned Linux suites on a local or remote Docker engine.

use anyhow::{Context as _, Result, bail, ensure};
use std::path::Path;
use std::process::{Command, Stdio};
use std::{env, io};
use testcontainers::GenericImage;
use testcontainers::core::Mount;

// Pin the manifest list, so the Docker engine selects its native Linux architecture.
const NIX: &str = "sha256:c6d705b3a31501522d4492c4c136d785618a593ea0f30a6be1cbf3e5d8e0fc90";

fn snapshot() -> Result<Vec<u8>> {
    let files = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--",
            ".cargo/config.toml",
            "Cargo.lock",
            "Cargo.toml",
            "LICENSE.md",
            "docs/reference/agent-skill.md",
            "benches/desktop",
            "clippy.toml",
            "crates",
            "flake.lock",
            "flake.nix",
            "justfile",
            "nix",
            "rust-toolchain.toml",
            "rustfmt.toml",
            "tests",
            "verification",
        ])
        .output()
        .context("List the tracked test sources")?;
    ensure!(files.status.success(), "Cannot list the test sources");

    // The index still lists files removed in the working tree.
    let mut archive = Command::new("tar");
    archive.args(["--no-xattrs", "-cf", "-", "--no-recursion", "--"]);
    for name in str::from_utf8(&files.stdout)?.split_terminator('\0') {
        if Path::new(name).try_exists()? {
            archive.arg(name);
        }
    }

    // macOS tar otherwise adds binary AppleDouble files with Rust source extensions.
    let source = archive
        .env("COPYFILE_DISABLE", "1")
        .stderr(Stdio::inherit())
        .output()
        .context("Archive the working files")?;
    ensure!(source.status.success(), "Cannot prepare the test sources");
    Ok(source.stdout)
}

fn main() -> Result<()> {
    use testcontainers::ImageExt as _;
    use testcontainers::runners::SyncRunner as _;

    let mut args = env::args().skip(1);
    let suite = args.next().unwrap_or_else(|| String::from("all"));
    ensure!(args.next().is_none(), "Expected one test suite");
    match suite.as_str() {
        "all" | "smoke" | "model" | "workspace" | "desktop" | "network" | "nixos" => (),
        _ => bail!("Unknown test suite {suite:?}"),
    }

    let request = GenericImage::new("docker.io/nixos/nix", "2.36.1")
        .with_digest(NIX)
        .with_container_name("kade-tests")
        .with_mount(Mount::volume_mount("kade-tests-nix-c6d705b3", "/nix"))
        .with_mount(Mount::volume_mount("kade-tests-cargo-v1", "/cache"))
        .with_copy_to("/snapshot.tar", snapshot()?)
        .with_security_opt("no-new-privileges")
        .with_cmd([
            "sh", "-ec",
            r#"exec 2>&1; mkdir /kade; cd /kade; tar -xmf /snapshot.tar; exec bash tests/container.sh "$1""#,
            "kade", &suite,
        ]);

    eprintln!("Starting Linux {suite} tests in Docker");
    let container = request.start().context(
        "Cannot start kade-tests. Check that Docker runs Linux containers and no other suite owns this name.",
    )?;
    io::copy(&mut container.stdout(true), &mut io::stdout().lock())?;

    let status = container
        .exit_code()?
        .context("Test output ended while the container was running")?;
    ensure!(
        status == 0,
        "Linux {suite} tests failed with exit code {status}"
    );

    Ok(())
}
