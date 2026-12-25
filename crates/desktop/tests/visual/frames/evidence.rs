//! Keep the first bad refresh and its neighbors, even if the final picture is right.

mod fault;

use self::fault::Fault;
use super::desktop::REFRESH;
use super::{Baseline, Desktop};
use anyhow::{Result, bail};
use image::{Rgba, RgbaImage};
use std::hash::DefaultHasher;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process};

pub(super) struct Report {
    name: String,
    seed: u64,
    folder: Option<PathBuf>,
    trace: String,
    previous: Option<RgbaImage>,
    checks: usize,
    fault: Option<Fault>,
    baseline: Baseline,
}

impl Report {
    pub(super) fn try_new(name: &str, baseline: Baseline) -> Result<Self> {
        let seed = env::var("SEED").map_or(Ok(0), |seed| seed.parse::<u64>())?;
        let folder = env::var_os("KADE_FRAME_DIR").map(|root| PathBuf::from(root).join(name));
        if let Some(path) = &folder {
            fs::create_dir_all(path)?;
        }

        Ok(Self {
            name: name.to_owned(),
            seed,
            folder,
            trace: "action\tnanoseconds_after_input\tphase\timage\n".into(),
            previous: None,
            checks: 0,
            fault: Fault::requested()?,
            baseline,
        })
    }

    pub(super) fn save(&self, label: &str, image: &RgbaImage) -> Result<()> {
        if let Some(folder) = &self.folder {
            image.save(folder.join(format!("{label}.png")))?;
        }
        self.baseline.check(label, image)
    }

    /// These actions have no intended animation. The first submitted frame and
    /// all later redraws must equal a full repaint of the settled state.
    pub(super) fn still(
        &mut self,
        desk: &mut Desktop,
        action: &str,
        ticks: u32,
    ) -> Result<RgbaImage> {
        let mut frames = vec![desk.draw()?, desk.tick(Duration::ZERO)?];
        for _ in 0..ticks {
            frames.push(desk.tick(REFRESH)?);
        }
        if let Some(fault) = self.fault {
            fault.inject(action, self.previous.as_ref(), &mut frames)?;
        }

        if let [first, .., last] = frames.as_slice()
            && first != last
        {
            let mut following = desk.tick(REFRESH)?;
            if self.fault == Some(Fault::Stuck) {
                following.clone_from(last);
            }
            frames.push(following);
        }

        let expected = desk.fresh()?;
        self.inspect(action, &frames, &expected)?;
        self.previous = Some(expected.clone());
        Ok(expected)
    }

    /// Observe a stable interval up to an exact host event. Partial intervals
    /// matter when a reply falls between two regular refreshes.
    pub(super) fn hold(
        &mut self,
        desk: &mut Desktop,
        action: &str,
        expected: &RgbaImage,
        interval: Range<Duration>,
    ) -> Result<()> {
        let fingerprint = signature(expected);
        let mut elapsed = interval.start;
        while elapsed < interval.end {
            let step = REFRESH.min(interval.end.saturating_sub(elapsed));
            let actual = desk.tick(step)?;
            elapsed += step;
            if actual != *expected {
                let after = desk.tick(REFRESH)?;
                let change = Difference {
                    before: expected,
                    expected,
                    actual: &actual,
                    after: &after,
                };
                return self.fail(action, elapsed, "pending", &change);
            }

            self.record(action, elapsed, "pending", fingerprint)?;
        }
        Ok(())
    }

    fn inspect(&mut self, action: &str, frames: &[RgbaImage], expected: &RgbaImage) -> Result<()> {
        use anyhow::Context as _;

        let signature = signature(expected);
        let previous = self.previous.take();
        for (index, image) in frames.iter().enumerate() {
            let delay = REFRESH * u32::try_from(index.saturating_sub(1))?;
            let phase = match index {
                0 => "immediate",
                1 => "parked",
                _ => "refresh",
            };

            if image != expected {
                let before = index
                    .checked_sub(1)
                    .map(|i| &frames[i])
                    .or(previous.as_ref())
                    .unwrap_or(image);
                let after = frames
                    .get((index + 1).max(2))
                    .context("missing following refresh for failed frame")?;
                let bad = Difference {
                    before,
                    expected,
                    actual: image,
                    after,
                };
                return self.fail(action, delay, phase, &bad);
            }

            self.record(action, delay, phase, signature)?;
        }

        Ok(())
    }

    fn record(&mut self, action: &str, delay: Duration, phase: &str, signature: u64) -> Result<()> {
        use std::fmt::Write as _;

        self.checks += 1;
        writeln!(
            self.trace,
            "{action}\t{}\t{phase}\t{signature:016x}",
            delay.as_nanos()
        )?;
        Ok(())
    }

    fn fail(
        &mut self,
        action: &str,
        delay: Duration,
        phase: &str,
        images: &Difference<'_>,
    ) -> Result<()> {
        self.record(action, delay, phase, signature(images.actual))?;
        self.record(
            action,
            delay + REFRESH,
            "following-refresh",
            signature(images.after),
        )?;
        self.record(
            action,
            delay + REFRESH,
            "expected",
            signature(images.expected),
        )?;
        let location = self.folder.clone().unwrap_or_else(|| {
            env::temp_dir().join(format!("kade-frames-{}-{}", process::id(), self.name))
        });
        fs::create_dir_all(&location)?;
        fs::write(location.join("trace.tsv"), &self.trace)?;
        let failure = location.join(action);
        images.save(&failure)?;

        bail!(
            "{action} {phase} at {delay:?}. See {}. Replay with {}",
            failure.display(),
            self.replay()
        )
    }

    fn replay(&self) -> String {
        let fault = self
            .fault
            .map_or_else(String::new, |f| format!("KADE_FRAME_FAULT={} ", f.name()));
        format!(
            "{fault}SEED={} KADE_FRAME_CASE={} cargo test --locked -p kade-desktop --features visual-tests --test visual",
            self.seed, self.name
        )
    }

    pub(super) fn finish(self) -> Result<()> {
        if let Some(fault) = self.fault {
            bail!("undetected {} fault", fault.name());
        }
        if let Some(path) = self.folder.as_ref() {
            fs::write(path.join("trace.tsv"), &self.trace)?;
            fs::write(path.join("replay.txt"), self.replay())?;
        }

        println!(
            "{} seed {} checked {} rendered states",
            self.name, self.seed, self.checks
        );
        Ok(())
    }
}

fn signature(image: &RgbaImage) -> u64 {
    use std::hash::Hasher as _;

    let mut hash = DefaultHasher::new();
    hash.write(image.as_raw());
    hash.finish()
}

struct Difference<'frame> {
    before: &'frame RgbaImage,
    expected: &'frame RgbaImage,
    actual: &'frame RgbaImage,
    after: &'frame RgbaImage,
}

impl Difference<'_> {
    fn save(&self, path: &Path) -> Result<()> {
        fs::create_dir_all(path)?;
        for (name, image) in [
            ("before", self.before),
            ("expected", self.expected),
            ("actual", self.actual),
            ("after", self.after),
        ] {
            image.save(path.join(format!("{name}.png")))?;
        }

        let (width, height) = self.expected.dimensions();
        let diff = RgbaImage::from_fn(width, height, |x, y| {
            if self.actual.get_pixel_checked(x, y) == Some(self.expected.get_pixel(x, y)) {
                Rgba([22, 23, 29, 255])
            } else {
                Rgba([255, 49, 119, 255])
            }
        });
        diff.save(path.join("diff.png"))?;
        Ok(())
    }
}
