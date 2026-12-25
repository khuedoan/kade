//! Export the entire catalog or replay a JSON line per captured interaction.
//!
//! Set `KADE_INTERACTION_REPORT` to a new output path. Set `KADE_INTERACTION_REPLAY`
//! to a capture file to recheck it against the current contracts.

use super::catalog::{self, Case};
use super::trace::{self, Evidence, Issue, Measurements, Problem, Trace};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};

#[derive(Deserialize)]
struct Run {
    id: String,
    route: Value,
    trace: Trace,
}

#[derive(Serialize)]
struct Row<'run> {
    #[serde(flatten)]
    case: &'run Case,
    #[serde(flatten)]
    status: Status<'run>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Status<'run> {
    Declared,
    Model {
        trace: &'run Trace,
        measurements: &'run Measurements,
    },
    Headless {
        trace: &'run Trace,
        measurements: &'run Measurements,
    },
    Display {
        trace: &'run Trace,
        measurements: &'run Measurements,
    },
    Failed {
        trace: &'run Trace,
        problem: &'run Problem,
    },
    Unverified {
        trace: &'run Trace,
        problem: &'run Problem,
    },
}

impl Row<'_> {
    fn write(&self, output: &mut impl Write) -> Result<()> {
        serde_json::to_writer(&mut *output, self)?;
        writeln!(output)?;
        Ok(())
    }
}

pub(crate) fn check(output: &mut impl Write, case: &Case, trace: &Trace) -> Result<()> {
    let result = trace::inspect(case, trace);
    let status = match &result {
        Ok(measurements) => match measurements.evidence {
            Evidence::Model => Status::Model {
                trace,
                measurements,
            },
            Evidence::Headless => Status::Headless {
                trace,
                measurements,
            },
            Evidence::Display => Status::Display {
                trace,
                measurements,
            },
        },
        Err(problem) => match problem.issue {
            Issue::Failed(_) => Status::Failed { trace, problem },
            Issue::Unverified(_) => Status::Unverified { trace, problem },
        },
    };

    Row { case, status }.write(output)?;
    if let Err(problem) = result {
        anyhow::bail!(
            "{} via {:?}, seed {}, frame {} — {:?}",
            case.id,
            case.route,
            trace.seed,
            problem.frame,
            problem.issue
        );
    }

    Ok(())
}

pub(crate) fn replay(input: impl BufRead, output: &mut impl Write) -> Result<()> {
    use anyhow::Context as _;

    let cases = catalog::cases();
    let mut count = 0;
    let mut problems = Vec::new();
    for line in input.lines() {
        count += 1;
        let Run { id, route, trace } = serde_json::from_str(&line?)
            .with_context(|| format!("Invalid interaction record on line {count}"))?;
        let case = cases
            .iter()
            .filter(|case| case.id == id)
            .find(|case| serde_json::to_value(case.route).is_ok_and(|value| value == route))
            .with_context(|| format!("Unknown action or path {id} via {route} on line {count}"))?;

        if let Err(error) = check(output, case, &trace) {
            problems.push(error.to_string());
        }
    }

    ensure!(count > 0, "No interaction records to replay");
    ensure!(problems.is_empty(), "{}", problems.join("\n"));
    Ok(())
}

#[test]
fn interaction_report() -> Result<()> {
    let output: Box<dyn Write> = match env::var_os("KADE_INTERACTION_REPORT") {
        Some(path) => Box::new(File::create_new(path)?),
        None => Box::new(io::sink()),
    };
    let mut writer = BufWriter::new(output);
    if let Some(path) = env::var_os("KADE_INTERACTION_REPLAY") {
        let result = replay(BufReader::new(File::open(path)?), &mut writer);
        writer.flush()?;
        return result;
    }

    for case in &catalog::cases() {
        Row {
            case,
            status: Status::Declared,
        }
        .write(&mut writer)?;
    }
    writer.flush()?;
    Ok(())
}
