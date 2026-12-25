use super::{ACCENT, Rig, rgb};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use kade_protocol::api::activity::PaneActivity;
use kade_protocol::frame;
use std::net::Shutdown;
use std::os::unix::fs as unix;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::{fs, io, thread};

impl Rig {
    pub(super) fn pixels(&self, window: u64) -> Result<image::RgbImage> {
        self.display.pixels(self.display.geometry(window)?)
    }

    pub(super) fn sidebar_tabs<const N: usize>(
        &self,
        window: u64,
        selected: usize,
    ) -> Result<Option<[u32; N]>> {
        let frame = self.pixels(window)?;

        // Program icons and pane maps have the same left border.
        let icon = |y| frame.get_pixel(20, y).0 == [0x30, 0x30, 0x30];
        let rows = (1..frame.height() - 5)
            .filter(|&y| !icon(y - 1) && (y..=y + 5).all(icon))
            .map(|y| y + 5)
            .collect::<Vec<_>>();
        let Ok(tabs) = <[u32; N]>::try_from(rows) else {
            return Ok(None);
        };

        let matches = tabs.iter().enumerate().all(|(index, &y)| {
            (frame.get_pixel(16, y).0 == [0x39, 0x39, 0x39]) == (index == selected)
        });
        Ok(matches.then_some(tabs))
    }

    pub(super) fn has_color(&self, window: u64, color: [u8; 3], count: usize) -> Result<bool> {
        Ok(self
            .pixels(window)?
            .pixels()
            .filter(|p| p.0 == color)
            .take(count)
            .count()
            == count)
    }
}
