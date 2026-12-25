//! Run each named libtest case once. Cargo alone accepts an empty selection.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};
use std::{env, io, result, slice};

type Result<T> = result::Result<T, Box<dyn Error>>;

#[derive(Default)]
struct Report {
    passed: usize,
    runs: BTreeMap<String, usize>,
}

impl Report {
    fn read(&mut self, line: &str) {
        let mut words = line.split_whitespace();
        if words.next() != Some("test") {
            return;
        }
        match (words.next(), words.next()) {
            (Some("result:"), Some("ok." | "FAILED.")) => {
                self.passed += words
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
            }
            (Some(name), Some("...")) => *self.runs.entry(name.to_owned()).or_default() += 1,
            _ => {}
        }
    }

    fn check(&self, names: &[String]) -> Result<()> {
        // A single --nocapture test can print in the middle of its own name.
        if names.len() > 1 {
            for name in names {
                if self.runs.get(name) != Some(&1) {
                    return Err(format!("Expected {name} to run once").into());
                }
            }
        }
        if names.is_empty() || self.passed != names.len() {
            return Err(
                format!("Passed {} of {} requested tests", self.passed, names.len()).into(),
            );
        }
        Ok(())
    }
}

fn tests() -> Command {
    let mut cmd = Command::new("cargo");
    cmd.args(["test", "--locked"]);
    cmd
}

fn run(names: &[String], args: &[String]) -> Result<()> {
    if names.is_empty() {
        return Err("No tests selected".into());
    }
    let mut child = tests()
        .args(args)
        .args(["--format", "pretty", "--exact"])
        .args(names)
        .args(["--color", "never"])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut report = Report::default();
    let output = BufReader::new(child.stdout.take().expect("piped test output"));
    let read = output.lines().try_for_each(|line| -> io::Result<()> {
        let line = line?;
        println!("{line}");
        report.read(&line);
        Ok(())
    });
    let status = child.wait()?;
    read?;
    if !status.success() {
        return Err(format!("cargo test failed with {status}").into());
    }
    report.check(names)
}

fn desktop(network: Option<&[String]>) -> Result<()> {
    const ISOLATE: &str = r#"target."cfg(target_os = \"linux\")".runner = ["unshare", "--user", "--map-current-user", "--keep-caps", "--net"]"#;
    const TARGET: [&str; 4] = ["--workspace", "--test", "desktop-e2e", "--"];
    let isolated: Vec<_> = include_str!("../network-cases")
        .lines()
        .map(String::from)
        .collect();
    if isolated.is_empty() {
        return Err("No isolated network cases".into());
    }
    if let Some(selected) = network {
        let names = if selected.is_empty() {
            &isolated
        } else {
            selected
        };
        if names != ["desktop::soak::iroh_soak"]
            && !Command::new("cargo")
                .args([
                    "build",
                    "--locked",
                    "-p",
                    "kade-transport",
                    "--example",
                    "test_relay",
                ])
                .status()?
                .success()
        {
            return Err("Cannot build the test relay".into());
        }
        let args = ["--config", ISOLATE]
            .into_iter()
            .chain(TARGET)
            .chain(["--ignored", "--nocapture"])
            .map(String::from)
            .collect::<Vec<_>>();
        for name in names {
            run(slice::from_ref(name), &args)?;
        }
        return Ok(());
    }

    let listing = tests()
        .args(TARGET)
        .args(["--include-ignored", "--list", "--format", "terse"])
        .stderr(Stdio::inherit())
        .output()?;
    if !listing.status.success() {
        return Err("Cannot list desktop tests".into());
    }
    let names = String::from_utf8(listing.stdout)?
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .filter(|name| {
            !matches!(*name, "frame_latency" | "tty_probe_child")
                && !isolated.iter().any(|n| n == name)
        })
        .map(String::from)
        .collect::<Vec<_>>();
    let args = TARGET
        .into_iter()
        .chain(["--include-ignored", "--test-threads=1", "--show-output"])
        .map(String::from)
        .collect::<Vec<_>>();
    run(&names, &args)
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("desktop") if args.len() == 1 => return desktop(None),
        Some("network") => return desktop(Some(&args[1..])),
        _ => {}
    }
    let count = args.iter().take_while(|arg| !arg.starts_with('-')).count();
    run(&args[..count], &args[count..])
}

#[test]
fn require_each_name_across_targets() {
    let names = ["a".to_owned(), "b".to_owned()];
    let mut report = Report::default();
    for name in &names {
        report.read(&format!("test {name} ... ok"));
        report.read("test result: ok. 1 passed; 0 failed");
    }
    assert!(report.check(&names).is_ok());
    report.read("test a ... ok");
    assert!(report.check(&names).is_err());
    let mut missing = Report::default();
    missing.read("test a ... ok");
    missing.read("test result: ok. 1 passed; 0 failed");
    assert_eq!(
        missing.check(&names).unwrap_err().to_string(),
        "Expected b to run once"
    );
}
