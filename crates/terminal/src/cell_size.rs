use crate::{Error, GridSize, Result};
use ghostty_vt::Terminal;
use std::num::NonZeroU16;

/// Pixel size of a terminal cell, independent of the viewer's font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSize {
    /// Horizontal pixels per column.
    pub width: NonZeroU16,
    /// Vertical pixels per row.
    pub height: NonZeroU16,
}

impl Default for CellSize {
    fn default() -> Self {
        Self::new(9, 19).expect("nonzero default cell size")
    }
}

impl CellSize {
    /// Return no size if either dimension is zero.
    #[must_use]
    pub fn new(width: u16, height: u16) -> Option<Self> {
        Some(Self {
            width: NonZeroU16::new(width)?,
            height: NonZeroU16::new(height)?,
        })
    }

    pub(super) fn from_grid((width, height): (u32, u32), grid: GridSize) -> Result<Self> {
        fn extent(pixels: u32, cells: u16) -> Result<NonZeroU16> {
            let cells = u32::from(cells);
            if cells == 0 || !pixels.is_multiple_of(cells) {
                return Err(Error::Grid);
            }

            Ok(NonZeroU16::try_from(u16::try_from(pixels / cells)?)?)
        }

        Ok(Self {
            width: extent(width, grid.columns)?,
            height: extent(height, grid.rows)?,
        })
    }

    /// Reflow the terminal and update the pixel dimensions for size reports.
    ///
    /// # Errors
    /// Propagates the terminal's allocation or resize failure.
    pub(super) fn resize(self, terminal: &mut Terminal, grid: GridSize) -> Result<()> {
        terminal.resize(
            grid.columns,
            grid.rows,
            u32::from(self.width.get()),
            u32::from(self.height.get()),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lean_snapshot_cells() {
        for case in include_str!("../tests/fixtures/cells.tsv").lines() {
            let [count, pixels, expected] =
                case.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let cells = count.parse().unwrap();
            let pixels = pixels.parse().unwrap();
            let size = expected.parse().unwrap();

            assert_eq!(
                CellSize::from_grid(
                    (pixels, 19),
                    GridSize {
                        columns: cells,
                        rows: 1
                    }
                )
                .ok(),
                CellSize::new(size, 19),
                "{case} width"
            );

            assert_eq!(
                CellSize::from_grid(
                    (9, pixels),
                    GridSize {
                        columns: 1,
                        rows: cells
                    }
                )
                .ok(),
                CellSize::new(9, size),
                "{case} height"
            );
        }
    }
}
