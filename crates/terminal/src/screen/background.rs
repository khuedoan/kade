use super::Screen;

/// A solid background that extends to the new edge until the next editor redraw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowExtension {
    /// Row in the viewport.
    pub row: u16,
    /// First column after the last cell painted by the editor.
    pub from: u16,
    /// RGB background of the painted cells.
    pub color: u32,
}

impl Screen {
    pub(super) fn extend_backgrounds(&mut self, old: &Self) {
        let (Some(previous), Some(columns)) = (old.editor_columns, self.editor_columns) else {
            return;
        };
        if old.rows.len() != self.rows.len() || old.background != self.background {
            return;
        }

        let mut retain = |fill: RowExtension| {
            if let Some(end) = self.fill_end(fill.row, fill.color)
                && (fill.from..columns).contains(&end)
                && !self
                    .cursor
                    .is_some_and(|c| c.visible && c.row == fill.row && c.column >= end)
            {
                self.pending_fills.push(RowExtension { from: end, ..fill });
            }
        };

        for &fill in &old.pending_fills {
            retain(fill);
        }
        if previous < columns {
            for (row, color) in old.solid_backgrounds(false) {
                retain(RowExtension {
                    row,
                    from: previous,
                    color,
                });
            }
            if !old.pending_fills.is_empty() {
                self.pending_fills.sort_unstable_by_key(|fill| fill.row);
            }
        }
    }

    fn extended_rows(&self) -> impl Iterator<Item = (u16, u32)> + Clone {
        self.pending_fills.iter().map(|fill| (fill.row, fill.color))
    }

    /// Rows whose background continues into the right margin.
    pub fn margin_rows(&self, partial: bool) -> impl Iterator<Item = (u16, u32)> {
        self.solid_backgrounds(partial).chain(self.extended_rows())
    }

    /// Extend an editor's background into the frame when it fills the right
    /// edge. Ignore short prompts, status lines and the selection highlight.
    #[must_use]
    pub fn margin_background(&self) -> u32 {
        let extended = self.extended_rows();
        let height = self.rows.len();
        if height < 3 {
            return self.background;
        }

        let mut extended = extended.peekable();
        let edge = self.paint_rows(false).map(move |(y, row)| {
            extended
                .next_if(|&(index, _)| index == y)
                .map_or(row.edge_background, |(_, color)| color)
        });

        let mut color = self.background;
        let mut votes = 0;
        for bg in edge.clone() {
            if votes == 0 {
                color = bg;
            }
            votes += if color == bg { 1 } else { -1 };
        }

        if color != self.background && edge.filter(|&bg| bg == color).count() * 3 >= height * 2 {
            color
        } else {
            self.background
        }
    }

    /// Find the end of an uninterrupted color band followed only by blank cells.
    /// Selection can hide the real background. Never infer a band from those colors.
    #[must_use]
    pub(crate) fn fill_end(&self, y: u16, color: u32) -> Option<u16> {
        let row = self.rows.get(usize::from(y))?;
        if row.selected {
            return None;
        }

        row.spans.iter().try_fold(0, |end, span| {
            (span.x == end && span.bg == color).then_some(span.x + span.cells)
        })
    }

    /// Return the application fill of rows that use one non-default color across the grid.
    pub(crate) fn solid_backgrounds(&self, partial: bool) -> impl Iterator<Item = (u16, u32)> {
        self.paint_rows(partial)
            .filter(|(_, row)| row.solid_background)
            .map(|(y, row)| (y, row.edge_background))
    }
}
