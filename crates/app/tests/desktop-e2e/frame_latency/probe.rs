//! Read the tested pixels and their scene ID in the same screencopy frame.
//! A terminal update can otherwise land between two capture requests.

use super::capture::{Capture, Region};
use super::ui_trace::monotonic_nanos;
use super::{Rect, scene};
use anyhow::{Result, ensure};
use std::time::Instant;

pub(super) struct Probe {
    source: Region,
    target: Region,
    marker: Region,
}

pub(super) struct Sample {
    pub sent: u64,
    pub finished: u64,
    pub captures: Vec<Captured>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Captured {
    pub at: u64,
    pub scene: Option<u32>,
    pub expected: bool,
}

impl Probe {
    pub(super) fn try_new(rect: Rect, target: Region) -> Result<Self> {
        let marker = Region {
            x: i32::try_from(rect.x + rect.width / 2)? - i32::from(scene::WIDTH / 2),
            y: i32::try_from(rect.y)? + i32::from(scene::TOP),
            width: i32::from(scene::WIDTH),
            height: i32::from(scene::SIDE),
        };
        ensure!(
            !marker.overlaps(target),
            "The marker would cover the tested pixels in {target:?}"
        );
        Ok(Self {
            source: marker.enclosing(target),
            marker,
            target,
        })
    }

    pub(super) fn observe(
        &self,
        capture: &mut Capture,
        sample: &mut Sample,
        deadline: Instant,
        expected: &impl Fn(&[u32]) -> bool,
    ) -> Result<()> {
        let mut marker = Vec::new();
        let mut target = Vec::new();

        loop {
            let (timestamp, pixels) = capture.sample(self.source, deadline)?;
            ensure!(
                Instant::now() < deadline,
                "No expected pixels in {:?}",
                self.target
            );

            let at = u64::try_from(timestamp.as_nanos())?;
            let earliest = sample.captures.last().map_or(sample.sent, |c| c.at);
            ensure!(
                (earliest..=monotonic_nanos()?).contains(&at),
                "Invalid capture timestamp"
            );

            self.source.crop(pixels, self.marker, &mut marker)?;
            self.source.crop(pixels, self.target, &mut target)?;
            let changed = expected(&target);
            sample.captures.push(Captured {
                at,
                scene: scene::decode(&marker),
                expected: changed,
            });
            if changed {
                return Ok(());
            }
        }
    }
}

impl Region {
    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    fn enclosing(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }

    fn crop(self, pixels: &[u32], region: Self, result: &mut Vec<u32>) -> Result<()> {
        use anyhow::Context as _;

        let stride = usize::try_from(self.width)?;
        ensure!(
            stride > 0 && pixels.len() == stride * usize::try_from(self.height)?,
            "The compositor clipped or scaled {self:?}"
        );
        let left = usize::try_from(region.x - self.x)?;
        let width = usize::try_from(region.width)?;

        result.clear();
        for y in region.y..region.y + region.height {
            let offset = usize::try_from(y - self.y)? * stride + left;
            result.extend_from_slice(
                pixels
                    .get(offset..offset + width)
                    .context("Probe outside screenshot")?,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn resize_keeps_the_marker_fixed_and_crops_both_sides_of_the_window() -> Result<()> {
        let wide = Rect {
            x: 80,
            y: 180,
            width: 1120,
            height: 540,
        };
        let compact = Rect {
            x: 355,
            width: 570,
            ..wide
        };
        for x in [360, 880] {
            let target = Region {
                x,
                y: 188,
                width: 2,
                height: 2,
            };
            let probe = Probe::try_new(wide, target)?;
            let resized = Probe::try_new(compact, target)?;
            assert_eq!(probe.marker.x, resized.marker.x);
            assert_eq!(probe.marker.y, resized.marker.y);
            assert_eq!(probe.marker.x, 628);
            assert_eq!(probe.marker.y, 182);

            let source = probe.source;
            let pixels: Vec<_> = (0..source.height)
                .flat_map(|y| {
                    (0..source.width).map(move |x| {
                        u32::try_from((source.y + y) * 1280 + source.x + x).expect("display pixel")
                    })
                })
                .collect();
            let mut crop = Vec::new();
            source.crop(&pixels, probe.marker, &mut crop)?;
            assert_eq!(crop.len(), 48);
            assert_eq!(crop[0], 182 * 1280 + 628);
            assert_eq!(crop[47], 183 * 1280 + 651);

            source.crop(&pixels, target, &mut crop)?;
            let start = u32::try_from(target.y * 1280 + x)?;
            assert_eq!(crop, [start, start + 1, start + 1280, start + 1281]);
            assert!(
                source.crop(&pixels[1..], target, &mut crop).is_err(),
                "clipped source"
            );
            assert!(
                Probe::try_new(wide, probe.marker).is_err(),
                "marker covers test"
            );
        }
        Ok(())
    }
}
