//! Measure frame construction from program colors on a 155 by 46 grid.
//! The timer excludes generation, PTY transport, GPU work and drawing.

use anyhow::{Result, ensure};
use kade_config::theme::TerminalColors;
use kade_terminal::{Emulator, GridSize};
use std::time::{Duration, Instant};
use std::{env, hint};

const GRID: GridSize = GridSize {
    columns: 155,
    rows: 46,
};
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 240);

#[derive(Clone, Copy, Debug)]
enum Pattern {
    Repeated,
    Gradient,
    Sparse,
}

impl Pattern {
    fn output(self, phase: u16) -> String {
        use std::fmt::Write as _;

        let mut output = String::from("\x1b[H");
        let rows = if matches!(self, Self::Sparse) {
            1
        } else {
            GRID.rows
        };
        for y in 0..rows {
            if y > 0 {
                output.push_str("\r\n");
            }
            for x in 0..GRID.columns {
                let (red, green, blue) = match self {
                    Self::Repeated | Self::Sparse => (40, 135 + (x % 2) * 65, 238),
                    Self::Gradient => {
                        ((x + 40) % 256, (y * 5 + 135) % 256, (x * 3 + y + 238) % 256)
                    }
                };
                let glyph = if phase == 0 { 'A' } else { 'B' };
                write!(output, "\x1b[38;2;{red};{green};{blue}m{glyph}")
                    .expect("writing to a String cannot fail");
            }
        }
        output
    }
}

fn main() -> Result<()> {
    let mut styles = vec![("original", TerminalColors::default())];
    if !env::args().any(|arg| arg == "--baseline") {
        styles.push((
            "forced",
            TerminalColors {
                force_palette_for_text: true,
                ..TerminalColors::default()
            },
        ));
    }

    for pattern in [Pattern::Sparse, Pattern::Repeated, Pattern::Gradient] {
        let stream = [pattern.output(0), pattern.output(1)];
        for (name, colors) in &styles {
            let mut terminal = Emulator::with_colors(colors.clone())?;
            terminal.resize(GRID)?;
            let mut samples = Vec::with_capacity(240);

            for i in 0..260 {
                let phase = i % 2;
                terminal.feed(stream[phase].as_bytes());
                let start = Instant::now();
                let screen = hint::black_box(terminal.screen()?);
                let elapsed = start.elapsed();

                let first = screen.spans().next().expect("visible first span");
                ensure!(first.text.starts_with(['A', 'B'][phase]));
                ensure!((first.fg == 0x28_87_ee) == (*name == "original"));
                if i >= 20 {
                    samples.push(elapsed);
                }
            }

            samples.sort_unstable();
            let n = samples.len();
            let quantile = |percent: usize| samples[(percent * n).div_ceil(100) - 1].as_nanos();
            let late = samples.iter().filter(|&&cost| cost > FRAME).count();
            println!(
                "{pattern:?},{name},{n},{},{},{},{},{late}",
                quantile(50),
                quantile(95),
                quantile(99),
                quantile(100),
            );
        }
    }

    Ok(())
}
