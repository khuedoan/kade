mod capture;
mod input;
mod interactions;
mod presentation;
mod probe;
mod regressions;
mod report;
#[path = "../../src/ui_trace/scene.rs"]
mod scene;
mod trace;

use super::desktop::Rig;
use super::ui_trace;
use super::wayland::Rect;
use anyhow::{Context as _, Result, ensure};
use capture::{Capture, Region};
use input::Trigger;
use probe::{Probe, Sample};
use report::Action;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, thread};
use ui_trace::{TRACE_PATH, monotonic_nanos};

const HZ: u32 = 240;
const BUDGET_NS: u64 = 1_000_000_000 / HZ as u64;
const GROUPS: &[&str] = &["chrome", "terminal", "workspace", "busy"];

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_responsiveness() -> Result<()> {
    exercise(
        &Rig::with_render_node(None)?,
        "all",
        0,
        Duration::ZERO,
        None,
    )
}

pub(crate) fn run() -> Result<()> {
    let samples: usize = env::var("KADE_FRAME_SAMPLES")
        .unwrap_or_else(|_| "6".into())
        .parse()?;
    ensure!((1..=200).contains(&samples), "Expected 1 to 200 samples");

    let group = env::var("KADE_FRAME_GROUP").unwrap_or_else(|_| "all".into());
    ensure!(
        group == "all" || GROUPS.contains(&group.as_str()),
        "KADE_FRAME_GROUP must be all, chrome, terminal, workspace, or busy"
    );

    let cadence = env::var("KADE_FRAME_CADENCE").unwrap_or_else(|_| "isolated".into());
    let pause = match cadence.as_str() {
        "isolated" => Duration::from_millis(1_100),
        "burst" => Duration::ZERO,
        _ => anyhow::bail!("KADE_FRAME_CADENCE must be isolated or burst"),
    };

    let mut rig = Rig::with_test_renderer()?;
    let trace_path = rig.path("ui-trace.jsonl");
    rig.display
        .env
        .insert(TRACE_PATH.into(), trace_path.as_os_str().to_owned());

    rig.display.env.insert(scene::ENABLE.into(), "1".into());

    println!("Sway headless {HZ} Hz · {cadence} input · {samples} samples per interaction");
    exercise(&rig, &group, samples, pause, Some(&trace_path))
}

fn exercise(
    rig: &Rig,
    group: &str,
    samples: usize,
    pause: Duration,
    trace_path: Option<&Path>,
) -> Result<()> {
    let display = &rig.display;
    display.set_refresh_rate(HZ)?;
    let (mut app, window) = rig.open(&[])?;
    rig.wait_for_host(window, "This computer")?;

    if let Some(path) = trace_path {
        ensure!(
            path.is_file(),
            "Run with the frame-trace feature to record GPUI timings"
        );
    }

    display.resize(window, 1120, 720)?;
    rig.shell_pid("shell ready")?;

    let mut bench = Bench {
        rig,
        window,
        capture: Capture::connect(&display.socket_path())?,
        samples,
        pause,
        actions: Vec::new(),
        trace_path,
    };

    for name in GROUPS
        .iter()
        .copied()
        .filter(|&name| group == "all" || group == name)
    {
        interactions::run(name, &mut bench).with_context(|| format!("{name} interactions"))?;
    }

    if let Some(path) = trace_path {
        let trace = trace::read(path, monotonic_nanos()?)?;

        for action in &bench.actions {
            trace.print(action)?;
        }
    }

    display.keys(&["alt+F4"])?;
    app.exited_cleanly()
}

struct Bench<'test> {
    rig: &'test Rig,
    window: u64,
    capture: Capture,
    samples: usize,
    pause: Duration,
    actions: Vec<Action>,
    trace_path: Option<&'test Path>,
}

impl Bench<'_> {
    fn rect(&self) -> Result<Rect> {
        self.rig.display.geometry(self.window)
    }

    fn measure(
        &mut self,
        (name, trigger): (&str, Trigger),
        region: Region,
        before: impl Fn(&[u32]) -> bool,
        after: impl Fn(&[u32]) -> bool,
        action: impl Fn() -> Result<()>,
        mut reset: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let mut samples = Vec::with_capacity(self.samples);
        let probe = self
            .trace_path
            .map(|_| Probe::try_new(self.rect()?, region))
            .transpose()?;
        let initial = |colors: &[u32]| before(colors) && !after(colors);

        for sample in 0..=self.samples {
            self.capture
                .wait_for(region, initial)
                .with_context(|| format!("{name}: initial frame, sample {sample}"))?;

            if sample != 0 {
                thread::sleep(
                    self.pause + Duration::from_micros(3_000 + (sample as u64 * 1_113) % 12_000),
                );
            }

            let deadline = Instant::now() + Duration::from_secs(2);
            let sent = monotonic_nanos()?;
            action().with_context(|| format!("{name}: input"))?;

            if let Some((probe, path)) = probe.as_ref().zip(self.trace_path) {
                let mut observation = Sample {
                    sent,
                    finished: sent,
                    captures: Vec::new(),
                };
                let changed = probe.observe(&mut self.capture, &mut observation, deadline, &after);
                observation.finished = monotonic_nanos()?;

                if let Err(error) = changed {
                    let trace = trace::read(path, observation.finished)?;
                    trace.failure(name, trigger, &observation);
                    return Err(error)
                        .with_context(|| format!("{name}: changed frame, sample {sample}"));
                }

                if sample != 0 {
                    samples.push(observation);
                }
            } else {
                self.capture
                    .wait_until(region, &after, deadline)
                    .with_context(|| format!("{name}: changed frame, sample {sample}"))?;
            }

            reset().with_context(|| format!("{name}: reset"))?;
        }

        self.capture
            .wait_for(region, initial)
            .with_context(|| format!("{name}: restored frame"))?;
        println!("{name}: {} visual checks passed", self.samples + 1);

        if !samples.is_empty() {
            self.actions.push(Action {
                name: name.to_owned(),
                trigger,
                samples,
            });
        }

        Ok(())
    }
}
