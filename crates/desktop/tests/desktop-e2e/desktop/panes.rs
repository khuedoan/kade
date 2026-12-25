use super::{GridSize, Rig};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::terminal::PaneControlStatus;
use nix::unistd::Pid;
use std::time::Duration;
use std::{fs, thread};

impl Rig {
    pub(super) fn pty_size(&self, pid: Pid) -> Result<GridSize> {
        let tty = format!("/proc/{pid}/fd/0");
        let size = fixture::text(self.display.cmd("stty").args(["-F", &tty, "size"]))?;
        let (rows, columns) = size.trim().split_once(' ').context("Missing PTY width")?;

        Ok(GridSize {
            rows: rows.parse()?,
            columns: columns.parse()?,
        })
    }

    pub(super) fn divider_at(&self, window: u64, x: u32) -> Result<bool> {
        let pixels = self.pixels(window)?;
        let [_, r, g, b] = DARK.chrome.to_be_bytes();
        let gap = |x| pixels.get_pixel(x, 240).0 == [r, g, b];
        Ok(gap(x - 2) && gap(x + 2) && !gap(x - 5) && !gap(x + 5))
    }
}
