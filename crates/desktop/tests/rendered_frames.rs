//! Check the observed frame before, during and after a renderer fault.

use anyhow::{Context as _, Result, bail, ensure};
use std::fs::File;
use std::path::Path;
use std::process::Command;
use std::{env, fs};
use tempfile::Builder;

const TICK: u64 = 4_166_667;
const FAULTS: [(&str, &str); 5] = [
    ("blank", "zoom"),
    ("shifted", "dock"),
    ("stale", "split"),
    ("stuck", "split"),
    ("delayed", "find"),
];

struct Frame<'a> {
    action: &'a str,
    time: u64,
    phase: &'a str,
    image: &'a str,
}

fn trace(text: &str, fault: &str, action: &str) -> Result<()> {
    let mut lines = text.lines();
    ensure!(lines.next() == Some("action\tnanoseconds_after_input\tphase\timage"));
    let mut frames = Vec::new();
    for line in lines {
        let mut fields = line.split('\t');
        let [Some(action), Some(time), Some(phase), Some(image), None] =
            [(); 5].map(|()| fields.next())
        else {
            bail!("Invalid frame {line}")
        };
        frames.push(Frame {
            action,
            time: time.parse()?,
            phase,
            image,
        });
    }
    let [.., before, bad, next, expected] = frames.as_slice() else {
        bail!("Incomplete {fault} trace")
    };
    ensure!([bad, next, expected].iter().all(|row| row.action == action));
    let stuck = fault == "stuck";
    if fault == "delayed" {
        ensure!(before.action != action && before.phase == "refresh" && before.image == bad.image);
        ensure!(bad.phase == "immediate" && bad.time == 0);
    } else {
        ensure!(before.action == action && before.image == expected.image);
        ensure!(before.phase == if stuck { "refresh" } else { "parked" });
        ensure!(before.time == if stuck { TICK } else { 0 });
        ensure!(bad.phase == "refresh" && bad.time == before.time + TICK);
    }
    if action == "split" {
        let prior = frames
            .iter()
            .rev()
            .find(|row| row.action != action)
            .context("Missing ready frame")?;
        ensure!(prior.action == "ready" && prior.image == bad.image);
    }
    ensure!(next.phase == "following-refresh" && expected.phase == "expected");
    ensure!(next.time == bad.time + TICK && expected.time == next.time);
    ensure!(next.image == if stuck { bad.image } else { expected.image });
    ensure!(bad.image != expected.image);
    Ok(())
}

fn evidence(root: &Path, fault: &str, action: &str) -> Result<()> {
    trace(&fs::read_to_string(root.join("trace.tsv"))?, fault, action)?;
    let dir = root.join(action);
    let read = |name| -> Result<Vec<u8>> {
        let bytes = fs::read(dir.join(name))?;
        ensure!(!bytes.is_empty(), "Empty {name}");
        Ok(bytes)
    };
    read("diff.png")?;
    let actual = read("actual.png")?;
    let expected = read("expected.png")?;
    ensure!(actual != expected);
    if action == "split" {
        ensure!(actual == fs::read(root.join("ready.png"))?);
    }
    ensure!(
        &read("before.png")?
            == if fault == "delayed" {
                &actual
            } else {
                &expected
            }
    );
    ensure!(&read("after.png")? == if fault == "stuck" { &actual } else { &expected });
    Ok(())
}

#[test]
#[ignore = "requires a native renderer"]
fn rendered_frames() -> Result<()> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/frame-checks");
    fs::create_dir_all(&base)?;
    let root = Builder::new().prefix("run-").tempdir_in(base)?.keep();
    println!("Frame evidence in {}", root.display());
    let visual = || {
        let mut cmd = Command::new("cargo");
        cmd.args([
            "test",
            "--locked",
            "-p",
            "kade-desktop",
            "--test",
            "visual",
            "--features",
            "visual-tests",
        ]);
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("KADE_FRAME_") {
                cmd.env_remove(key);
            }
        }
        cmd.env("SEED", env::var_os("SEED").unwrap_or_else(|| "0".into()));
        cmd
    };
    let matrix = root.join("matrix");
    for key in ["KADE_FRAME_DIR", "KADE_FRAME_REPLAY"] {
        ensure!(
            visual().env(key, &matrix).status()?.success(),
            "{key} failed"
        );
    }
    for (fault, action) in FAULTS {
        let log = File::create(root.join(format!("{fault}.log")))?;
        let dir = root.join(fault);
        let status = visual()
            .env("KADE_FRAME_CASE", "dark-100")
            .env("KADE_FRAME_DIR", &dir)
            .env("KADE_FRAME_FAULT", fault)
            .stdout(log.try_clone()?)
            .stderr(log)
            .status()?;
        ensure!(!status.success(), "Accepted {fault} at {action}");
        evidence(&dir.join("dark-100"), fault, action)
            .with_context(|| format!("{fault} at {action}"))?;
    }
    Ok(())
}

#[test]
fn checks_images_and_signatures_on_both_sides_of_each_fault() -> Result<()> {
    for (fault, action) in FAULTS {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let folder = root.join(action);
        fs::create_dir(&folder)?;
        let delayed = fault == "delayed";
        let stuck = fault == "stuck";
        let before = if delayed { "old" } else { "new" };
        let after = if stuck { "old" } else { "new" };
        let mut rows = String::from("action\tnanoseconds_after_input\tphase\timage\n");
        let mut add = |name: &str, time, phase: &str, image: &str| {
            use std::fmt::Write as _;
            writeln!(rows, "{name}\t{time}\t{phase}\t{image}").unwrap();
        };
        if action == "split" {
            add("ready", TICK, "refresh", "old");
            fs::write(root.join("ready.png"), "old")?;
        }
        let at = if delayed {
            add("hover", TICK, "refresh", "old");
            add(action, 0, "immediate", "old");
            0
        } else {
            add(action, 0, "parked", "new");
            if stuck {
                add(action, TICK, "refresh", "new");
            }
            let at = if stuck { TICK * 2 } else { TICK };
            add(action, at, "refresh", "old");
            at
        };
        add(action, at + TICK, "following-refresh", after);
        add(action, at + TICK, "expected", "new");
        fs::write(root.join("trace.tsv"), &rows)?;
        for (name, data) in [
            ("before.png", before),
            ("after.png", after),
            ("expected.png", "new"),
            ("actual.png", "old"),
            ("diff.png", "diff"),
        ] {
            fs::write(folder.join(name), data)?;
        }
        evidence(root, fault, action)?;
        for name in ["before.png", "after.png"] {
            let path = folder.join(name);
            let original = fs::read(&path)?;
            fs::write(&path, "other")?;
            assert!(evidence(root, fault, action).is_err());
            fs::write(path, original)?;
        }
        if action == "split" {
            fs::write(root.join("ready.png"), "other")?;
            assert!(evidence(root, fault, action).is_err());
            assert!(trace(&rows.replace("ready", "initial"), fault, action).is_err());
        }
        if stuck {
            assert!(trace(&rows.replace("refresh\tnew", "refresh\told"), fault, action).is_err());
        }
    }
    Ok(())
}
