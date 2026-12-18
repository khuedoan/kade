//! Host layout and PTY dimensions for the initial grid and later resizes.

use kade_protocol::terminal::GridSize;
use kade_session::terminal::Grid;
use portable_pty::PtySize;

pub(super) const fn is_wide(grid: GridSize) -> bool {
    grid.columns / 2 >= grid.rows
}

pub(super) const fn measured(grid: Grid) -> PtySize {
    let (width, height) = grid.cells();
    PtySize {
        rows: grid.rows(),
        cols: grid.columns(),
        pixel_width: grid.columns() * width,
        pixel_height: grid.rows() * height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_pixels_follow_the_corresponding_cell_counts() {
        let grid = GridSize {
            columns: 132,
            rows: 43,
        };

        assert_eq!(
            measured(grid.try_into().unwrap()),
            PtySize {
                rows: 43,
                cols: 132,
                pixel_width: 1188,
                pixel_height: 817,
            }
        );
    }

    #[test]
    fn two_columns_per_row_is_the_wide_split_threshold() {
        let grid = GridSize {
            columns: 86,
            rows: 43,
        };

        assert!(is_wide(grid));
        assert!(!is_wide(GridSize {
            columns: 85,
            ..grid
        }));
    }
}
