use super::Rig;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::window::TiledLayout;
use nix::unistd::Pid;
use std::cmp::Ordering;
use std::fs;

impl Rig {
    fn accessibility_query(&self, args: &[&str]) -> Result<String> {
        fixture::text(
            self.display
                .cmd("python3")
                .args(["-c", include_str!("accessibility.py")])
                .args(args),
        )
    }

    pub(super) fn accessible(&self, args: &[&str]) -> Result<()> {
        self.accessibility_query(args).map(|_| ())
    }

    pub(super) fn forget_picker(&self, window: u64, query: &str) -> Result<()> {
        self.palette("Forget saved host")?;
        self.accessible(&["Select a machine to forget…"])?;
        self.filter_picker(window, query)
    }

    pub(super) fn remote_hosts(&self) -> Result<()> {
        self.palette("Manage machines")?;
        self.accessible(&["Find a machine…"])
    }

    fn accessible_files(&self, window: u64, shell: Pid) -> Result<()> {
        let mut listing = String::from("\x1b[2J\x1b[H");
        for index in 0..130 {
            let file = format!("{index}.txt");
            fs::write(self.path(&file), "text")?;
            listing.push_str(&file);
            listing.push(' ');
        }

        let last = self.path("last.png");
        let color = [144, 69, 214];
        image::RgbImage::from_pixel(160, 120, image::Rgb(color)).save(&last)?;
        listing.push_str("last.png\r\n");
        fs::write(self.path("listing"), listing)?;
        self.cmd("cd && cat listing")?;

        let grid = self.pty_size(shell)?;
        self.palette("Preview visible file")?;
        self.accessible(&[self.path("0.txt").to_str().unwrap()])?;
        self.display.type_text("last.png", 4)?;
        self.accessible(&[last.to_str().unwrap(), "press"])?;
        fixture::until("the last file opens through AT-SPI", || {
            self.has_color(window, color, 4000)
        })?;
        ensure!(self.pty_size(shell)? == grid, "preview resized the shell");

        self.accessible(&["Open in pane", "press"])?;
        self.accessible(&["File pane last.png"])?;
        fixture::until(
            "the image shares the window with the original terminal",
            || Ok(self.pty_size(shell)? != grid && self.has_color(window, color, 4000)?),
        )?;
        self.screenshot(Some(window), "file-pane.png")?;

        self.accessible(&["Zoom file pane", "press"])?;
        self.accessible(&["Restore file pane"])?;
        fixture::until("zoom keeps the selected image visible", || {
            self.has_color(window, color, 4000)
        })?;
        self.screenshot(Some(window), "file-pane-zoom.png")?;
        self.accessible(&["Restore file pane", "press"])?;
        self.accessible(&["Close file pane", "press"])?;
        fixture::until("closing the document restores the same terminal", || {
            Ok(self.pty_size(shell)? == grid && !self.has_color(window, color, 4000)?)
        })?;
        self.expect_shell(shell, "input still reaches the original shell")
    }
}
