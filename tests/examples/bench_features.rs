//! Check the resolved benchmark dispatcher, including renamed and forwarded features.

use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::path::Path;
use std::process::Command;

fn check(package: &Path) -> Result<(), Box<dyn Error>> {
    let graph = Command::new("cargo")
        .current_dir(package)
        .args([
            "tree",
            "--locked",
            "--edges",
            "normal,build,dev,features",
            "--prefix",
            "none",
            "--format",
            "{f}|{p}",
        ])
        .output()?;
    if !graph.status.success() {
        return Err(String::from_utf8(graph.stderr)?.into());
    }
    let mut missing = BTreeSet::from(["gpui", "gpui_platform"]);
    for line in String::from_utf8(graph.stdout)?.lines() {
        let Some((features, id)) = line.split_once('|') else {
            continue;
        };
        for feature in features.split(',') {
            match feature {
                "test-support" => return Err(format!("{id} enables test-support").into()),
                "bench-support" => {
                    missing.remove(id.split_whitespace().next().ok_or("Missing crate name")?);
                }
                _ => {}
            }
        }
    }
    if !missing.is_empty() {
        return Err(format!("Missing bench-support on {missing:?}").into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::args_os()
        .nth(1)
        .ok_or("Expected the benchmark package path")?;
    check(Path::new(&path))
}

#[test]
fn only_the_benchmark_dispatcher_can_run() -> Result<(), Box<dyn Error>> {
    use std::fs;
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let package = |dir: &str, name: &str, body: &str| {
        let path = root.join(dir);
        fs::create_dir_all(path.join("src"))?;
        fs::write(path.join("src/lib.rs"), "")?;
        fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n{body}\n"),
        )
    };
    package(
        "gpui",
        "gpui",
        "[features]\ndefault=[]\nbench-support=[]\ntest-support=[]\nextra=['test-support']",
    )?;
    package("platform", "gpui_platform", "[features]\nbench-support=[]")?;
    package(
        "wrapper",
        "wrapper",
        "[dependencies]\nrenamed={package='gpui',path='../gpui',features=['extra']}",
    )?;
    for (feature, extra, failure) in [
        ("bench-support", "", None),
        ("default", "", Some("Missing bench-support")),
        ("test-support", "", Some("enables test-support")),
        (
            "bench-support",
            "[build-dependencies]\nwrapper={path='wrapper'}",
            Some("enables test-support"),
        ),
    ] {
        package(
            "",
            "bench",
            &format!(
                "[workspace]\n[dev-dependencies]\ngpui={{path='gpui',features=['{feature}']}}\ngpui_platform={{path='platform',features=['bench-support']}}\n{extra}"
            ),
        )?;
        let status = Command::new("cargo")
            .current_dir(root)
            .args(["generate-lockfile", "--offline", "--quiet"])
            .status()?;
        assert!(status.success(), "Failed to resolve fixture");
        if let Some(reason) = failure {
            let error = check(root).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        } else {
            check(root)?;
        }
    }
    Ok(())
}
