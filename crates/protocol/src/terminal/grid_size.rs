use kade_session::terminal::Grid;

impl TryFrom<GridSize> for Grid {
    type Error = &'static str;

    fn try_from(size: GridSize) -> Result<Self, Self::Error> {
        Self::checked(size.columns, size.rows).ok_or("Invalid terminal dimensions")
    }
}

impl From<Grid> for GridSize {
    fn from(grid: Grid) -> Self {
        Self {
            columns: grid.columns(),
            rows: grid.rows(),
        }
    }
}

/// Terminal dimensions in text cells. A measured grid can be empty before layout.
/// Clamp local measurements before use. Reject invalid dimensions from the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridSize {
    /// Horizontal cell count.
    pub columns: u16,
    /// Vertical cell count.
    pub rows: u16,
}

impl GridSize {
    /// Local and hosted terminals start at this size before the first viewer attaches.
    pub const INITIAL: Self = Self {
        columns: Grid::INITIAL.columns(),
        rows: Grid::INITIAL.rows(),
    };

    /// Largest grid accepted by the terminal protocol.
    pub const MAX: Self = Self {
        columns: Grid::MAX.columns(),
        rows: Grid::MAX.rows(),
    };

    /// Fit a local measurement to the range supported by the host.
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            columns: self.columns.clamp(1, Self::MAX.columns),
            rows: self.rows.clamp(1, Self::MAX.rows),
        }
    }

    /// Encode rows, columns, cell width and cell height in network byte order.
    #[must_use]
    pub fn encode(grid: Grid) -> [u8; 8] {
        let (width, height) = grid.cells();
        let mut bytes = [0; 8];
        let fields = [grid.rows(), grid.columns(), width, height];
        for (field, value) in bytes.as_chunks_mut().0.iter_mut().zip(fields) {
            *field = value.to_be_bytes();
        }
        bytes
    }

    /// Reject invalid grids and PTY pixel extents.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Grid> {
        let (&[rows, columns, width, height], []) = bytes.as_chunks() else {
            return None;
        };
        Grid::checked(u16::from_be_bytes(columns), u16::from_be_bytes(rows))?
            .with_cells(u16::from_be_bytes(width), u16::from_be_bytes(height))
    }
}
