//! Move a copy-mode cursor across wrapped rows and wide characters.

use crate::{Emulator, GridSize, Result};
use ghostty_vt::screen::CellWide;
use ghostty_vt::terminal::{Point, PointCoordinate};

/// Direction and stopping rule for a single-row character search in copy mode.
#[derive(Clone, Copy)]
pub struct CharacterMotion {
    /// Search toward the start of the row.
    pub backwards: bool,
    /// Stop one character before the match in the direction of travel.
    pub till: bool,
}

/// Destination of a copy-mode word movement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WordMotion {
    /// Start of the next word.
    Forward,
    /// Start of the current or preceding word.
    Backward,
    /// Last character of the current or next word.
    End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WordCell {
    Space,
    Word,
    Punctuation,
}

impl Emulator {
    /// Return the target column of a counted character search on the cursor row. A repeated
    /// search can skip the preceding stop.
    ///
    /// # Errors
    /// Fails if the terminal cannot read the requested cells.
    pub fn find_character(
        &mut self,
        cursor: (u16, u16),
        character: char,
        motion: CharacterMotion,
        mut count: u16,
        repeat: bool,
    ) -> Result<Option<u16>> {
        let (column, row) = cursor;
        let CharacterMotion { backwards, till } = motion;
        count = count.max(1);

        let terminal = self.term.get();
        let cell = |x| {
            terminal
                .grid_ref(Point::Viewport(PointCoordinate { x, y: row.into() }))?
                .cell()
        };

        let column = if cell(column)?.wide()? == CellWide::SpacerTail {
            column.saturating_sub(1)
        } else {
            column
        };

        let mut previous = column;

        for distance in 1..self.dimensions.columns {
            let Some(x) = (if backwards {
                column.checked_sub(distance)
            } else {
                column
                    .checked_add(distance)
                    .filter(|x| *x < self.dimensions.columns)
            }) else {
                break;
            };

            let cell = cell(x)?;
            if matches!(cell.wide()?, CellWide::SpacerHead | CellWide::SpacerTail) {
                continue;
            }

            if cell.codepoint()? == character as u32 && (!repeat || !till || previous != column) {
                count -= 1;
                if count == 0 {
                    return Ok(Some(if till { previous } else { x }));
                }
            }

            previous = x;
        }

        Ok(None)
    }

    /// Find the first nonblank character or the last written character on the row. Return
    /// column zero if the row has no match.
    ///
    /// # Errors
    /// Fails if the terminal cannot read the row.
    pub fn copy_line_edge(&mut self, row: u16, end: bool) -> Result<u16> {
        let columns = self.dimensions.columns;
        let terminal = self.term.get();

        for offset in 0..columns {
            let x = if end { columns - 1 - offset } else { offset };
            let cell = terminal
                .grid_ref(Point::Viewport(PointCoordinate { x, y: row.into() }))?
                .cell()?;
            let character = char::from_u32(cell.codepoint()?).unwrap_or('\0');
            if character != '\0' && (end || !character.is_whitespace()) {
                return Ok(x);
            }
        }

        Ok(0)
    }

    /// Move across paragraph boundaries and return the target row in the resulting viewport.
    ///
    /// # Errors
    /// Fails if the terminal cannot locate the scrollback or read a row.
    pub fn copy_paragraph(&mut self, row: u16, backwards: bool, mut count: u16) -> Result<u16> {
        let terminal = self.term.get();
        let scrollbar = terminal.scrollbar()?;
        let start = scrollbar.offset + u64::from(row);

        let has_text = |row: u64| -> Result<bool> {
            let y = u32::try_from(row)?;

            for x in 0..self.dimensions.columns {
                let cell = terminal
                    .grid_ref(Point::Screen(PointCoordinate { x, y }))?
                    .cell()?;
                let character = char::from_u32(cell.codepoint()?).unwrap_or('\0');
                if character != '\0' && !character.is_whitespace() {
                    return Ok(true);
                }
            }

            Ok(false)
        };

        let mut target = start;
        let mut text_seen = has_text(start)?;
        count = count.max(1);

        for distance in 1..scrollbar.total.min(65_536) {
            let Some(y) = (if backwards {
                start.checked_sub(distance)
            } else {
                start.checked_add(distance).filter(|y| *y < scrollbar.total)
            }) else {
                break;
            };

            target = y;
            let has_text = has_text(y)?;
            if !has_text && text_seen {
                count -= 1;
                if count == 0 {
                    break;
                }
            }

            text_seen = has_text;
        }

        Ok(self.reveal_copy_row(target, scrollbar.offset))
    }

    /// Reveal a word boundary and return its viewport coordinates. In whitespace-only mode
    /// punctuation stays part of the word.
    ///
    /// # Errors
    /// Fails if the terminal cannot locate the scrollback or read a cell.
    pub fn move_by_word(
        &mut self,
        column: u16,
        row: u16,
        movement: WordMotion,
        whitespace_only: bool,
    ) -> Result<Option<(u16, u16)>> {
        let GridSize { columns, rows } = self.dimensions;
        let terminal = self.term.get();
        let scrollbar = terminal.scrollbar()?;

        let stride = u64::from(columns) + 1;
        let index = |x: u16, y: u64| y * stride + u64::from(x);
        let point = |index: u64| -> Result<PointCoordinate> {
            Ok(PointCoordinate {
                x: u16::try_from(index % stride)?,
                y: u32::try_from(index / stride)?,
            })
        };

        let row = scrollbar.offset + u64::from(row.min(rows - 1));
        let mut start = index(column.min(columns - 1), row);
        let cursor = terminal.grid_ref(Point::Screen(point(start)?))?.cell()?;
        if cursor.wide()? == CellWide::SpacerTail {
            start -= 1;
        }

        let classify = |position| -> Result<Option<WordCell>> {
            let location = point(position)?;
            if location.x == columns {
                let last = Point::Screen(PointCoordinate {
                    x: columns - 1,
                    ..location
                });
                let wrapped = terminal.grid_ref(last)?.row()?.is_wrapped()?;
                return Ok((!wrapped).then_some(WordCell::Space));
            }

            let cell = terminal.grid_ref(Point::Screen(location))?.cell()?;
            if matches!(cell.wide()?, CellWide::SpacerTail | CellWide::SpacerHead) {
                return Ok(None);
            }

            let character = char::from_u32(cell.codepoint()?).unwrap_or('\0');
            let kind = if character == '\0' || character.is_whitespace() {
                WordCell::Space
            } else if whitespace_only || character.is_alphanumeric() || character == '_' {
                WordCell::Word
            } else {
                WordCell::Punctuation
            };
            Ok(Some(kind))
        };

        let limit = 65_536;
        let end = scrollbar.total * stride;
        let backwards = movement == WordMotion::Backward;
        let mut cells = (1..=limit)
            .map_while(|distance| {
                if backwards {
                    start.checked_sub(distance)
                } else {
                    start
                        .checked_add(distance)
                        .filter(|&position| position < end)
                }
            })
            .filter_map(|position| {
                classify(position)
                    .transpose()
                    .map(|kind| kind.map(|kind| (position, kind)))
            });

        let initial = classify(start)?;
        let mut destination = None;

        if movement == WordMotion::Forward {
            let mut in_start_word = initial != Some(WordCell::Space);
            for cell in cells {
                let (position, kind) = cell?;
                if in_start_word && Some(kind) == initial {
                    continue;
                }

                in_start_word = false;
                if kind != WordCell::Space {
                    destination = Some(position);
                    break;
                }
            }
        } else {
            let mut word = None;
            for cell in &mut cells {
                let (position, kind) = cell?;
                if word.is_some_and(|word| word != kind) {
                    break;
                }

                if kind != WordCell::Space {
                    word = Some(kind);
                    destination = Some(position);
                }
            }
        }

        let Some(destination) = destination else {
            return Ok(None);
        };

        let target = point(destination)?;
        Ok(Some((
            target.x,
            self.reveal_copy_row(target.y.into(), scrollbar.offset),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_motions_traverse_wide_cells_soft_wraps_and_history() -> Result<()> {
        use WordMotion::{Backward, End, Forward};

        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 12,
            rows: 3,
        })?;
        terminal.feed("a猫b word-two\r\nnext\r\nlast\r\n".as_bytes());

        terminal.scroll_to_edge(crate::ScrollbackEdge::Top);
        assert_eq!(terminal.move_by_word(0, 0, End, false)?, Some((3, 0)));
        assert_eq!(terminal.move_by_word(2, 0, Backward, false)?, Some((0, 0)));
        assert_eq!(terminal.move_by_word(5, 0, Forward, false)?, Some((9, 0)));
        assert_eq!(terminal.move_by_word(5, 0, Forward, true)?, Some((0, 2)));
        assert_eq!(terminal.move_by_word(0, 2, Backward, true)?, Some((5, 0)));

        terminal.scroll_to_edge(crate::ScrollbackEdge::Bottom);
        assert_eq!(terminal.move_by_word(0, 0, Backward, true)?, Some((5, 0)));
        assert_eq!(terminal.scroll_position()?.0, 0);

        Ok(())
    }

    #[test]
    fn character_find_counts_matches_without_crossing_rows_or_wide_cells() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 14,
            rows: 4,
        })?;
        terminal.feed("a猫:x:y\r\nz:z\r\n".as_bytes());

        let find = CharacterMotion {
            backwards: false,
            till: false,
        };
        let till = CharacterMotion { till: true, ..find };
        let reverse = CharacterMotion {
            backwards: true,
            ..find
        };

        assert_eq!(
            terminal.find_character((0, 0), ':', till, 1, false)?,
            Some(1)
        );
        assert_eq!(
            terminal.find_character((1, 0), ':', till, 1, true)?,
            Some(4)
        );

        assert_eq!(
            terminal.find_character((0, 0), ':', find, 2, false)?,
            Some(5)
        );
        assert_eq!(
            terminal.find_character((6, 0), ':', reverse, 2, true)?,
            Some(3)
        );

        assert_eq!(
            terminal.find_character((2, 0), '猫', reverse, 1, false)?,
            None
        );
        assert_eq!(terminal.find_character((5, 0), 'z', find, 1, false)?, None);

        Ok(())
    }
}
