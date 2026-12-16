//! Build and traverse a changed frame while the previous frame is still visible.
use anyhow::{Result, ensure};
use kade_terminal::{Emulator, FrameUpdate, GridSize};
use std::env;
use std::hint::black_box;
use std::time::Instant;

fn main() -> Result<()> {
    let count = if env::args().any(|arg| arg == "--smoke") {
        4
    } else {
        500
    };
    for (name, rows) in [("line", 1), ("screen", 48)] {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 160,
            rows: 48,
        })?;
        let mut displayed = terminal.screen()?;
        let inputs = ["a", "b"].map(|letter| {
            let line = format!("\x1b[32m{}\x1b[0m", letter.repeat(150));
            format!("\x1b[H{}", vec![line; rows].join("\r\n"))
        });
        let mut samples = Vec::with_capacity(count);
        for i in 0..=count {
            let start = Instant::now();
            terminal.feed(inputs[i % 2].as_bytes());
            let FrameUpdate::Ready(frame) = terminal.frame(Instant::now())? else {
                anyhow::bail!("Missing changed frame")
            };
            for span in frame.spans() {
                black_box(span);
            }
            black_box(&displayed);
            let elapsed = start.elapsed();
            if i != 0 {
                samples.push(elapsed);
            }
            displayed = frame;
        }
        let text = displayed.grid_text();
        ensure!(text.lines().filter(|line| line.starts_with('a')).count() == rows);
        samples.sort_unstable();
        println!(
            "{name} n={count} median {:?} p95 {:?}",
            samples[count / 2],
            samples[(95 * count).div_ceil(100) - 1]
        );
    }
    Ok(())
}
