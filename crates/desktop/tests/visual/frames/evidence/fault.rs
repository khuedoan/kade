//! Inject a transient frame error or a stale image that persists after the last check.

use anyhow::{Result, bail, ensure};
use image::{RgbaImage, imageops};
use std::env;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    Blank,
    Shifted,
    Stale,
    Delayed,
    Stuck,
}

impl Fault {
    pub(super) fn requested() -> Result<Option<Self>> {
        let Some(name) = env::var_os("KADE_FRAME_FAULT") else {
            return Ok(None);
        };

        match name.to_str() {
            Some("blank") => Ok(Some(Self::Blank)),
            Some("shifted") => Ok(Some(Self::Shifted)),
            Some("stale") => Ok(Some(Self::Stale)),
            Some("delayed") => Ok(Some(Self::Delayed)),
            Some("stuck") => Ok(Some(Self::Stuck)),
            _ => bail!("unknown KADE_FRAME_FAULT {}", name.display()),
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::Shifted => "shifted",
            Self::Stale => "stale",
            Self::Delayed => "delayed",
            Self::Stuck => "stuck",
        }
    }

    pub(super) fn inject(
        self,
        action: &str,
        previous: Option<&RgbaImage>,
        frames: &mut [RgbaImage],
    ) -> Result<()> {
        use anyhow::Context as _;

        let target = match self {
            Self::Blank => "zoom",
            Self::Shifted => "dock",
            Self::Stale | Self::Stuck => "split",
            Self::Delayed => "find",
        };
        if action != target {
            return Ok(());
        }

        let previous = previous.context("missing pre-action image")?;

        let index = match self {
            Self::Stuck => {
                let last = frames.last_mut().context("missing last tick")?;
                ensure!(last != previous, "no visible change at {action}");
                last.clone_from(previous);
                return Ok(());
            }
            Self::Delayed => {
                frames[0].clone_from(previous);
                1
            }
            Self::Blank | Self::Shifted | Self::Stale => 2,
        };
        ensure!(frames.len() > index + 1, "no recovery frame for {target}");
        let bad = &mut frames[index];
        match self {
            Self::Blank => {
                bad.fill(0);
                for alpha in bad.iter_mut().skip(3).step_by(4) {
                    *alpha = 255;
                }
            }
            Self::Shifted => {
                let x = bad.width() - 168;
                let controls = imageops::crop_imm(bad, x, 8, 166, 64).to_image();
                imageops::replace(bad, &controls, i64::from(x) + 1, 8);
            }
            Self::Stale | Self::Delayed | Self::Stuck => bad.clone_from(previous),
        }

        ensure!(
            frames[index] != frames[index + 1],
            "fault did not change {action}"
        );
        Ok(())
    }
}
