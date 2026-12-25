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

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_prompt_navigation() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let pid = rig.shell_pid("initial shell")?;

    rig.cmd(r"for c in 45 90 135; do printf '\033]133;A\007\033[48;2;23;70;%sm  marked prompt  \033[0m\033]133;B\007\033]133;C\007\n' $c; seq 1 100; printf '\033]133;D;0\007'; done; printf '\033[48;2;23;70;180m    live    \033[0m\n'")?;
    fixture::until("live output after the marked prompts", || {
        rig.has_color(window, [23, 70, 180], 600)
    })?;

    for (key, color) in [
        ("alt+Up", 135),
        ("alt+Up", 90),
        ("alt+Up", 45),
        ("alt+Down", 90),
        ("alt+Down", 135),
        ("alt+Down", 180),
    ] {
        rig.display.keys(&[key])?;
        fixture::until(&format!("{key} moves to marker {color}"), || {
            rig.has_color(window, [23, 70, color], 600)
        })?;
    }

    rig.expect_shell(pid, "input at the live prompt")?;
    Ok(())
}

pub(super) fn activity(rig: &Rig) -> Result<Vec<PaneActivity>> {
    use kade_protocol::api::framing::{ACTIVITY_CATALOG, CATALOG_SUBSCRIBE};

    let mut stream = UnixStream::connect(rig.endpoint())?;
    stream.set_read_timeout(Some(WAIT))?;
    frame::write_frame(&mut stream, CATALOG_SUBSCRIBE, ACTIVITY_CATALOG)?;

    let mut rows = Vec::new();
    loop {
        match frame::read_frame(&mut stream)? {
            (b'm' | b'z', _) => (),
            (b'a', data) => rows.push(serde_json::from_slice(&data)?),
            (b'x', _) => return Ok(rows),
            (op, _) => anyhow::bail!("Unexpected activity frame {op}"),
        }
    }
}
