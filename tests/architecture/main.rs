//! Check declared dependencies and source boundaries, including inactive target code.

mod dependencies;
mod source;

use serde::Deserialize;
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

#[derive(Deserialize)]
struct Workspace {
    workspace_root: PathBuf,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<dependencies::Dependency>,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

fn cargo(command: &str, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = Command::new(env!("CARGO"))
        .args([command, "--locked", "--offline"])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn workspace() -> Result<Workspace, Box<dyn Error>> {
    let json = cargo("metadata", &["--no-deps", "--format-version=1"])?;
    Ok(serde_json::from_str(&json)?)
}

#[test]
fn only_application_crates_are_binaries() -> Result<(), Box<dyn Error>> {
    let workspace = workspace()?;
    let mut binaries: Vec<_> = workspace
        .packages
        .iter()
        .flat_map(|package| &package.targets)
        .filter(|target| target.kind.iter().any(|kind| kind == "bin"))
        .map(|target| target.name.as_str())
        .collect();
    binaries.sort_unstable();
    assert_eq!(binaries, ["kade", "kade-desktop", "kade-mobile"]);
    Ok(())
}

#[test]
fn the_terminal_build_does_not_load_lua() -> Result<(), Box<dyn Error>> {
    let dependencies = cargo(
        "tree",
        &[
            "-p",
            "kade-terminal",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
        ],
    )?;
    assert!(
        !dependencies.lines().any(|line| line.starts_with("mlua ")),
        "Keep Lua in the application and server configuration loaders"
    );
    Ok(())
}

#[test]
fn workspace_boundaries() -> Result<(), Box<dyn Error>> {
    let workspace = workspace()?;
    let mut errors = dependencies::check(&workspace, dependencies::EXCEPTIONS);
    source::check(&workspace, &mut errors)?;

    errors.sort();
    assert!(
        errors.is_empty(),
        "Boundary violations:\n{}",
        errors.join("\n")
    );

    Ok(())
}
