//! Use the same reviewed landmarks for native draws and archived PNGs.

mod controls;

use super::panes;
use anyhow::{Result, bail, ensure};
use image::RgbaImage;
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) struct Baseline {
    platform: Platform,
    theme: &'static str,
    percent: u16,
}

#[derive(Clone, Copy)]
enum Platform {
    Mac,
    Linux,
}

impl Baseline {
    pub(super) fn try_new(platform: &str, theme: &'static str, percent: u16) -> Result<Self> {
        let platform = match platform {
            "macos" => Platform::Mac,
            "linux" => Platform::Linux,
            other => bail!("no reviewed baseline for {other}"),
        };
        ensure!(
            matches!(percent, 100 | 125 | 150 | 200),
            "no calibrated markers at {percent}%"
        );
        Ok(Self {
            platform,
            theme,
            percent,
        })
    }

    pub(super) fn check(self, label: &str, image: &RgbaImage) -> Result<()> {
        let scale = |value: u32| value * u32::from(self.percent) / 100;
        let size = (scale(1136), scale(536));
        ensure!(
            image.dimensions() == size,
            "{label} expected {size:?} pixels"
        );

        if self.percent == 100 {
            controls::compare(self.platform, self.theme, label, image)?;
        }

        let Some((x, y)) = self.marker(label) else {
            return Ok(());
        };
        let color = if label == "initial" {
            [197, 35, 91]
        } else {
            [20, 151, 200]
        };

        let marker = image
            .enumerate_pixels()
            .find(|(_, _, pixel)| pixel.0[..3] == color)
            .map(|(left, top, _)| (left, top));
        ensure!(
            marker == Some((x, y)),
            "{label} marker at {marker:?}, expected ({x}, {y})"
        );
        Ok(())
    }

    // Fira Mono rounds the terminal origin and cell advances separately.
    // Scale the divider movement, not the already rounded text coordinates.
    fn marker(self, label: &str) -> Option<(u32, u32)> {
        let (left, top, split, floating) = match self.percent {
            100 => (266, 97, 718, (445, 165)),
            125 => (332, 121, 897, (556, 206)),
            150 => (399, 144, 1076, (666, 247)),
            200 => (532, 194, 1436, (890, 330)),

            _ => return None,
        };
        let step = 32 * u32::from(self.percent) / 100;

        match label {
            "initial" | "zoom" => Some((left, top)),
            "split" | "restored" | "docked" | "hover" | "center" | "release" => Some((split, top)),
            "move" | "reverse" => Some((split + step, top)),
            "continue" => Some((split + step * 2, top)),
            "float" => Some(floating),
            _ => None,
        }
    }

    pub(super) fn replay(self, folder: &Path) -> Result<()> {
        use anyhow::Context as _;

        let load = |label: &str| {
            let path = folder.join(format!("{label}.png"));
            let image = image::open(&path)
                .with_context(|| path.display().to_string())?
                .into_rgba8();
            self.check(label, &image)?;
            Ok(image)
        };

        let initial = load("initial")?;
        panes::check_cursor(&initial, |name, _| load(name))?;
        let scale = f32::from(self.percent) / 100.;
        panes::check_ready(&load("waiting")?, &load("ready")?, scale)?;

        let split = load("split")?;
        drop(load("zoom")?);
        ensure!(load("restored")? == split, "zoom did not restore split");
        drop(load("float")?);
        ensure!(load("docked")? == split, "dock did not restore split");

        let hover = load("hover")?;
        let moved = load("move")?;
        drop(load("continue")?);
        ensure!(load("reverse")? == moved, "reverse changed pixels");
        ensure!(
            load("center")? == hover && load("release")? == hover,
            "divider jumped on release"
        );
        panes::check_find(&load("find")?, &load("final")?)?;

        if self.theme == "dark" && self.percent == 100 {
            super::replies::replay(load)?;
        }
        println!("checked {}", folder.display());
        Ok(())
    }
}
