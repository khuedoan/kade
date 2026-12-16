//! Measure terminal frame construction independently of the window and GPU.

use anyhow::{Result, ensure};
use kade_terminal::{Emulator, GridSize};
use std::env;
use std::sync::Arc;
use std::time::Instant;

const GRID: GridSize = GridSize {
    columns: 155,
    rows: 46,
};
const LINES: usize = 220;
const LINE_HEIGHT: u16 = 14;

fn main() -> Result<()> {
    let pairs = match env::args().nth(1).as_deref() {
        Some("--smoke") => 1,
        Some("--quick") => 6,
        _ => 36,
    };

    for (name, line) in [
        ("log", "    compile      atlas / terminal       ok"),
        ("full", &"0123456789".repeat(15)),
        ("unicode", &"a\u{301} 👩‍💻 図 ".repeat(15)),
        ("alternating", &"ab".repeat(75)),
    ] {
        let output = if name == "alternating" {
            "\x1b[32ma\x1b[34mb".repeat(75)
        } else {
            format!("\x1b[32m{line}")
        };

        let mut terminal = Emulator::try_new()?;
        terminal.resize(GRID)?;
        let mut lines = Vec::with_capacity(LINES);
        for index in 1..=LINES {
            if index > 1 {
                terminal.feed(b"\r\n");
            }
            terminal.feed(format!("\x1b[36m{index:03}\x1b[0m {output}\x1b[0m").as_bytes());
            lines.push(format!("{index:03} {line}").trim_end().to_owned());
        }

        let bottom = LINES - usize::from(GRID.rows);
        ensure!(terminal.screen()?.grid_text() == lines[bottom..].join("\n"));

        for (offset, pixels) in [(0, 4_u16), (0, 28), (0, 680), (7, 4)] {
            let height = f32::from(LINE_HEIGHT);
            if offset > 0 {
                ensure!(terminal.scroll_pixels(-f32::from(offset), height));
            }
            let initial = terminal.screen()?;
            let mut samples = Vec::with_capacity(pairs * 2);

            for pair in 0..=pairs {
                let delta = f32::from(pixels);
                for (movement, distance) in [(-delta, offset + pixels), (delta, offset)] {
                    let now = Instant::now();
                    let moved = terminal.scroll_pixels(movement, height);
                    let frame = terminal.screen()?;
                    let elapsed = now.elapsed();

                    let rows = distance.div_ceil(LINE_HEIGHT);
                    let start = bottom - usize::from(rows);
                    ensure!(moved && terminal.scroll_position()?.0 == u64::try_from(start)?);
                    let offset_px = f32::from(rows * LINE_HEIGHT - distance);
                    ensure!(terminal.scroll_offset().to_bits() == offset_px.to_bits());
                    if offset > 0 {
                        ensure!(Arc::ptr_eq(&frame, &initial));
                    }
                    ensure!(
                        frame.grid_text()
                            == lines[start..start + usize::from(GRID.rows)].join("\n")
                    );

                    if pair != 0 {
                        samples.push(elapsed);
                    }
                }
            }

            samples.sort_unstable();
            let n = samples.len();
            let median = (samples[n / 2 - 1] + samples[n / 2]) / 2;
            let p95 = samples[(95 * n).div_ceil(100) - 1];
            println!("{name} {pixels} px from {offset}  n={n}  median={median:?}  p95={p95:?}");
        }
    }

    Ok(())
}
