use vstd::prelude::*;

verus! {

/// Dimensions of a grid accepted by the PTY.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Grid {
    columns: u16,
    rows: u16,
    cell_width: u16,
    cell_height: u16,
}

impl View for Grid {
    type V = (u16, u16, u16, u16);

    closed spec fn view(&self) -> Self::V {
        (self.columns, self.rows, self.cell_width, self.cell_height)
    }
}

impl Grid {
    /// All accepted grids fit the terminal buffer and PTY pixel fields.
    #[verifier::type_invariant]
    pub closed spec fn valid(&self) -> bool {
        &&& 0 < self.columns <= 600
        &&& 0 < self.rows <= 300
        &&& 1 <= self.columns * self.rows <= 180000
        &&& 0 < self.columns * self.cell_width <= u16::MAX
        &&& 0 < self.rows * self.cell_height <= u16::MAX
    }

    /// Grid before the desktop measures the first visible pane.
    pub exec const INITIAL: Self = Self {
        columns: 80,
        rows: 24,
        ..Self::LIMIT
    };

    /// Maximum supported terminal dimensions.
    pub exec const MAX: Self = Self::LIMIT;

    const LIMIT: Self = Self {
        columns: 600,
        rows: 300,
        cell_width: 9,
        cell_height: 19,
    };

    /// Validate dimensions before allocating or resizing a terminal.
    #[must_use]
    #[verifier::nonlinear]
    pub const fn checked(columns: u16, rows: u16) -> (grid: Option<Self>)
        ensures
            grid.is_some() <==> 0 < columns <= 600 && 0 < rows <= 300,
            grid.is_some() ==> grid.unwrap()@ == (columns, rows, 9, 19),
    {
        if columns == 0 || rows == 0 || columns > Self::LIMIT.columns || rows > Self::LIMIT.rows {
            return None;
        }
        Some(Self {
            columns,
            rows,
            ..Self::LIMIT
        })
    }

    /// Only the size owner can change the PTY grid. A cell-only change also needs a resize.
    #[must_use]
    pub const fn resize(self, wanted: Self, authorized: bool) -> (next: Option<Self>)
        ensures
            next.is_some() <==> authorized && self@ != wanted@,
            next matches Some(size) ==> size == wanted,
    {
        if authorized && (self.columns != wanted.columns || self.rows != wanted.rows
            || self.cell_width != wanted.cell_width || self.cell_height != wanted.cell_height) {
            Some(wanted)
        } else {
            None
        }
    }

    /// Set nonzero pixel dimensions that fit the PTY window size fields.
    #[must_use]
    #[verifier::nonlinear]
    pub const fn with_cells(self, width: u16, height: u16) -> (grid: Option<Self>)
        ensures
            grid.is_some() <==> 0 < self@.0 * width <= u16::MAX && 0 < self@.1 * height <= u16::MAX,
            grid.is_some() ==> grid.unwrap()@ == (self@.0, self@.1, width, height),
    {
        proof { use_type_invariant(&self); }
        if width == 0
            || height == 0
            || self.columns.checked_mul(width).is_none()
            || self.rows.checked_mul(height).is_none()
        {
            return None;
        }
        Some(Self {
            cell_width: width,
            cell_height: height,
            ..self
        })
    }

    /// Pixel width and height of one terminal cell.
    #[must_use]
    pub const fn cells(self) -> (u16, u16) {
        (self.cell_width, self.cell_height)
    }

    /// Width in cells.
    #[must_use]
    pub const fn columns(self) -> u16 {
        self.columns
    }

    /// Height in cells.
    #[must_use]
    pub const fn rows(self) -> u16 {
        self.rows
    }
}

}
