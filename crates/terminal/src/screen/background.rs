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

#[cfg(test)]
mod tests {
    use super::RowExtension;
    use crate::tests::restore;
    use crate::{Emulator, GridSize};

    #[test]
    fn an_unchanged_status_line_covers_new_columns_until_the_editor_repaints() {
        let mut term = Emulator::try_new().unwrap();
        term.resize(GridSize {
            columns: 66,
            rows: 6,
        })
        .unwrap();
        term.feed(b"\x1b[?1049h\x1b[5;1H\x1b[48;2;161;206;196m\x1b[2K atlas.rs\x1b[0m");
        let initial = term.screen().unwrap();
        assert_eq!(initial.pending_fills, []);

        for cols in [67, 68, 68, 74, 70] {
            term.resize(GridSize {
                columns: cols,
                rows: 6,
            })
            .unwrap();

            term.feed(b"\x1b[?2026h\x1b[?25l\x1b[?2026l");
            let last = term.screen().unwrap();
            assert_eq!(
                last.pending_fills,
                [RowExtension {
                    row: 4,
                    from: 66,
                    color: 0xa1_ce_c4
                }]
            );
            assert_eq!(last.spans().map(|s| s.cells).sum::<u16>(), 66);
            assert_eq!(
                term.dimensions(),
                GridSize {
                    columns: cols,
                    rows: 6
                }
            );
        }

        term.feed(b"\x1b[5;1H\x1b[48;2;161;206;196m\x1b[2K changed\x1b[0m");
        let current = term.screen().unwrap();
        assert_eq!(current.pending_fills, []);
        assert_eq!(
            current.solid_backgrounds(false).next(),
            Some((4, 0xa1_ce_c4))
        );

        term.resize(GridSize {
            columns: 75,
            rows: 6,
        })
        .unwrap();
        term.feed(b"\x1b[5;1H\x1b[2K\x1b[48;2;161;206;196m short\x1b[0m");
        let partial = term.screen().unwrap();
        assert_eq!(partial.pending_fills, []);
        assert_eq!(partial.solid_backgrounds(false).next(), None);
    }

    #[test]
    fn a_late_status_update_can_reach_an_intermediate_width_but_never_cover_the_cursor() {
        let mut term = Emulator::try_new().unwrap();
        term.resize(GridSize {
            columns: 10,
            rows: 5,
        })
        .unwrap();
        term.feed(b"\x1b[?1049h\x1b[48;2;10;20;30m\x1b[2K\x1b[0m");
        term.screen().unwrap();

        term.resize(GridSize {
            columns: 13,
            rows: 5,
        })
        .unwrap();
        term.feed(b"\x1b[48;2;10;20;30m12345678901\x1b[0m\x1b[2;1H");
        let update = term.screen().unwrap();
        assert_eq!(
            update.pending_fills,
            [RowExtension {
                row: 0,
                from: 11,
                color: 0x0a_14_1e
            }]
        );

        term.feed(b"\x1b[1;12H\x1b[?25h");
        let cursor = term.screen().unwrap();
        assert_eq!(cursor.pending_fills, []);
    }

    #[test]
    fn primary_screen_rows_never_inherit_an_editor_fill() {
        let mut term = Emulator::try_new().unwrap();
        term.resize(GridSize {
            columns: 40,
            rows: 5,
        })
        .unwrap();
        term.feed(b"\x1b[48;2;161;206;196m\x1b[2K\x1b[0m");
        term.screen().unwrap();

        term.resize(GridSize {
            columns: 50,
            rows: 5,
        })
        .unwrap();
        let current = term.screen().unwrap();
        assert_eq!(current.pending_fills, []);

        term.feed(b"\x1b[?1049h\x1b[48;2;161;206;196m\x1b[40X\x1b[0m");
        let alternate = term.screen().unwrap();
        assert_eq!(alternate.pending_fills, []);
    }

    #[test]
    fn a_replacement_snapshot_cannot_inherit_extensions_from_the_previous_grid() {
        let mut term = Emulator::try_new().unwrap();
        term.resize(GridSize {
            columns: 10,
            rows: 5,
        })
        .unwrap();
        term.feed(b"\x1b[?1049h\x1b[48;2;10;20;30m\x1b[2K\x1b[0m");
        term.screen().unwrap();

        let mut other = Emulator::try_new().unwrap();
        other
            .resize(GridSize {
                columns: 15,
                rows: 5,
            })
            .unwrap();
        other.feed(b"\x1b[?1049h\x1b[48;2;10;20;30m\x1b[10X\x1b[0m\x1b[2;1H");
        restore(&mut term, other.term.get()).unwrap();
        assert_eq!(term.screen().unwrap().pending_fills, []);
    }
}
