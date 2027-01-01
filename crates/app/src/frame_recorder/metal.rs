//! Mac-only bridge. Diagnostic readback is opt-in and only the aggregate
//! signature, color match count and marker ID leave the recorder.

use super::scene;
use crate::ui_trace::metal::{Feedback, Outcome, Probe};
use anyhow::{Context as _, Result, ensure};
use gpui_platform_macos::presentation::{self, Event, Options, Sample};
use std::env;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub(super) struct Metal {
    events: Receiver<Event>,
    color: Option<u32>,
}

impl Metal {
    pub(super) fn open() -> Result<Self> {
        let marker =
            (env::var_os(scene::ENABLE).as_deref() == Some("1".as_ref())).then_some(Sample {
                left: None,
                top: usize::from(scene::TOP),
                width: usize::from(scene::WIDTH),
                height: usize::from(scene::SIDE),
            });
        let probe = env::var_os("KADE_UI_METAL_PROBE")
            .map(|value| parse_probe(&value.to_string_lossy(), marker.is_some()))
            .transpose()?;
        let worker_delay = env::var_os("KADE_UI_METAL_TEST_DELAY_MS")
            .map(|value| value.to_string_lossy().parse::<u64>())
            .transpose()?
            .unwrap_or_default();
        ensure!(worker_delay <= 100, "worker delay must be at most 100 ms");

        let options = Options {
            observe_refresh: env::var_os("KADE_UI_REFRESH_TIMES").as_deref() == Some("1".as_ref()),
            marker,
            probe: probe.map(|(area, _)| area),
            worker_delay: Duration::from_millis(worker_delay),
        };
        let events = presentation::subscribe(options).context("Metal trace is already active")?;

        Ok(Self {
            events,
            color: probe.map(|(_, color)| color),
        })
    }

    pub(super) fn drain(
        &self,
        nanos: impl Fn(Instant) -> u64 + Copy,
    ) -> impl Iterator<Item = Feedback> {
        self.events
            .try_iter()
            .map(move |event| self.feedback(event, nanos))
    }

    fn feedback(&self, event: Event, nanos: impl Fn(Instant) -> u64 + Copy) -> Feedback {
        match event {
            Event::Refresh {
                callback,
                previous,
                target,
            } => Feedback::Refresh {
                callback: nanos(callback),
                previous: previous.map(nanos),
                target: target.map(nanos),
            },
            Event::Acquire {
                start,
                end,
                background,
                drawable,
            } => Feedback::Acquire {
                start: nanos(start),
                end: nanos(end),
                background,
                drawable,
            },
            Event::Attempt {
                id,
                start,
                ready,
                end,
                result,
            } => Feedback::Attempt {
                id,
                start: nanos(start),
                ready: ready.map(nanos),
                end: nanos(end),
                outcome: match result {
                    presentation::Outcome::Submitted {
                        drawable,
                        maximum_drawables,
                        commit,
                    } => Outcome::Submitted {
                        drawable,
                        maximum_drawables,
                        commit: nanos(commit),
                    },
                    presentation::Outcome::Deferred => Outcome::Deferred,
                    presentation::Outcome::Discarded => Outcome::Discarded,
                },
            },
            Event::Completed {
                id,
                gpu_start,
                gpu_end,
                callback,
                success,
                marker,
                probe,
            } => Feedback::Completed {
                id,
                gpu_start: gpu_start.map(nanos),
                gpu_end: gpu_end.map(nanos),
                callback: nanos(callback),
                success,
                scene: marker.as_deref().and_then(scene::decode),
                probe: probe
                    .as_deref()
                    .zip(self.color)
                    .map(|(pixels, color)| summarize(pixels, color)),
            },
            Event::Skipped { id, callback } => Feedback::Skipped {
                id,
                callback: nanos(callback),
            },
            Event::Presented { id, at, callback } => Feedback::Presented {
                id,
                at: at.map(nanos),
                callback: nanos(callback),
            },
        }
    }
}

fn parse_probe(value: &str, marked: bool) -> Result<(Sample, u32)> {
    let mut fields = value.split(',');
    let mut number = || -> Result<usize> {
        Ok(fields
            .next()
            .context("expected left,top,width,height,RRGGBB")?
            .parse()?)
    };
    let area = Sample {
        left: Some(number()?),
        top: number()?,
        width: number()?,
        height: number()?,
    };
    ensure!(
        (1..=1024).contains(&area.width) && (1..=256).contains(&area.height),
        "expected a positive probe up to 1024 × 256 device pixels"
    );
    let strip = usize::from(scene::TOP)..usize::from(scene::TOP + scene::SIDE);
    ensure!(
        !marked || area.top >= strip.end || area.top.saturating_add(area.height) <= strip.start,
        "content probe must exclude scene marker rows"
    );

    let color = fields.next().context("missing probe color")?;
    ensure!(
        fields.next().is_none() && color.len() == 6,
        "expected RRGGBB"
    );

    Ok((area, u32::from_str_radix(color, 16)?))
}

fn summarize(pixels: &[u32], color: u32) -> Probe {
    let mut probe = Probe {
        signature: 0xcbf2_9ce4_8422_2325,
        matches: 0,
        first: None,
        last: None,
    };
    for (index, pixel) in pixels.iter().enumerate() {
        let rgb = pixel & 0xff_ffff;
        probe.signature = (probe.signature ^ u64::from(rgb)).wrapping_mul(0x100_0000_01b3);
        if rgb == color {
            probe.first.get_or_insert(index);
            probe.last = Some(index);
            probe.matches += 1;
        }
    }

    probe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_checks_exact_rgb_and_rejects_unbounded_or_malformed_regions() {
        let (area, color) = parse_probe("520,70,4,1,11c65d", true).expect("known test swatch");
        assert_eq!(area.left, Some(520));
        let pixels = [0xff11_c65e, 0xff11_c65d, 0, 0x0011_c65d];
        let result = summarize(&pixels, color);
        assert_eq!(result.matches, 2);
        assert_eq!((result.first, result.last), (Some(1), Some(3)));

        parse_probe("0,1,80,2,112233", true).expect_err("overlaps marker");
        parse_probe("0,1,80,2,112233", false).expect("marker disabled");
        parse_probe("0,4,80,2,112233", true).expect("below marker");

        let blank = summarize(&[0; 4], color);
        assert_ne!(result.signature, blank.signature);
        assert_eq!(blank.first, None);

        for bad in [
            "0,0,0,2,ffffff",
            "0,1,1,257,111111",
            "0,0,10,10,zzzzzz",
            "1,2,3",
        ] {
            assert!(parse_probe(bad, false).is_err(), "{bad}");
        }
    }
}
