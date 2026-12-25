use super::Rig;
use crate::fixture;
use anyhow::{Result, ensure};
use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame, Rgba, RgbaImage};
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

const FRAME_MS: u32 = 300;

fn write_pair(path: &Path, repeat: Repeat, colors: [[u8; 3]; 2]) -> Result<()> {
    let mut encoder = GifEncoder::new(File::create(path)?);
    encoder.set_repeat(repeat)?;

    for [r, g, b] in colors {
        let pixels = RgbaImage::from_pixel(160, 120, Rgba([r, g, b, 255]));
        let delay = Delay::from_numer_denom_ms(FRAME_MS, 1);
        encoder.encode_frame(Frame::from_parts(pixels, 0, 0, delay))?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn animated_preview_loops_and_stops_on_the_last_frame() -> Result<()> {
    use anyhow::Context as _;

    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let pid = rig.shell_pid("the shell accepts input")?;

    let looping = rig.path("loop.gif");
    let once = rig.path("once.gif");
    let first = [31, 175, 92];
    let second = [161, 23, 51];
    let last = [26, 134, 218];
    write_pair(&looping, Repeat::Infinite, [first, second])?;
    write_pair(&once, Repeat::Finite(1), [[248, 159, 35], last])?;

    let listing = rig.path("listing");
    fs::write(
        &listing,
        format!(
            "\x1b[2J\x1b[H{}\r\n{}\r\n\x1b[48;2;46;95;180m        \x1b[0m\r\n",
            looping.display(),
            once.display()
        ),
    )?;
    rig.cmd(&format!("cat {}", fixture::shell_path(&listing)))?;
    let visible = |color| rig.has_color(window, color, 100);
    fixture::until("the shell shows both files", || visible([46, 95, 180]))?;

    rig.palette("Preview file")?;
    rig.cmd(looping.to_str().context("GIF path")?)?;
    fixture::until("the first animation frame", || visible(first))?;
    fixture::until("the second animation frame", || visible(second))?;
    fixture::until("the animation starts again", || visible(first))?;

    rig.display.keys(&["Right"])?;
    fixture::until("the next file reaches its last frame", || visible(last))?;

    let start = Instant::now();
    fixture::until("one full cycle after playback stops", || {
        ensure!(visible(last)?, "A timer replaced the final frame");
        Ok(start.elapsed() >= Duration::from_millis(2 * u64::from(FRAME_MS)))
    })?;

    rig.display.keys(&["Escape"])?;
    assert_eq!(rig.shell_pid("focus returns to the shell")?, pid);

    Ok(())
}
