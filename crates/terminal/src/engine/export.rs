//! Bound exports while Ghostty writes them, before allocating a full copy.

use super::Engine;
use crate::{ExportError, SCROLLBACK_BYTES};
use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::selection::Selection;
use ghostty_vt::snapshot;
use ghostty_vt::terminal::{Point, PointCoordinate, PointSpace};
use kade_protocol::api::block::{CaptureFormat, CaptureRange};
use kade_protocol::terminal::SNAPSHOT_RECORD_LIMIT;
use std::io::{self, ErrorKind, Write};

#[derive(Default)]
struct BoundedBytes<const LIMIT: usize> {
    bytes: Vec<u8>,
    exceeded: bool,
}

fn export<const LIMIT: usize>(
    write: impl FnOnce(&mut dyn Write) -> Result<(), ghostty_vt::Error>,
) -> Result<Vec<u8>, ExportError> {
    let mut output = BoundedBytes::<LIMIT>::default();
    let result = write(&mut output);
    if output.exceeded {
        return Err(ExportError::Limit);
    }
    result?;
    Ok(output.bytes)
}

impl<const LIMIT: usize> Write for BoundedBytes<LIMIT> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > LIMIT - self.bytes.len() {
            self.exceeded = true;
            return Err(ErrorKind::FileTooLarge.into());
        }

        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Engine {
    /// Encode the active screens and the retained history for a new viewer.
    ///
    /// # Errors
    /// Fails if the terminal cannot serialize its state within the page budget.
    pub fn snapshot(&self) -> Result<Vec<u8>, ExportError> {
        const LIMIT: usize = SCROLLBACK_BYTES + SNAPSHOT_RECORD_LIMIT;
        export::<LIMIT>(|bytes| snapshot::encode_to(&self.inner, bytes))
    }

    /// Export a selection without exceeding the caller's memory budget.
    ///
    /// # Errors
    /// Fails for an invalid selection, formatting error or oversized result.
    pub fn capture<const LIMIT: usize>(
        &self,
        format: CaptureFormat,
        range: CaptureRange,
    ) -> Result<Vec<u8>, ExportError> {
        let terminal = &self.inner;
        let format = match format {
            CaptureFormat::Text => Format::Plain,
            CaptureFormat::Vt => Format::Vt,
            CaptureFormat::Html => Format::Html,
        };
        let mut options = FormatterOptions::new().with_format(format).with_trim(true);

        let origin = PointCoordinate { x: 0, y: 0 };
        let bounds = match range {
            CaptureRange::History => None,
            CaptureRange::Screen => Some((
                Point::Active(origin),
                Point::Active(PointCoordinate {
                    x: terminal.cols()?.saturating_sub(1),
                    y: u32::from(terminal.rows()?.saturating_sub(1)),
                }),
            )),
            CaptureRange::ToCursor { screen_only } => {
                let mut cursor = PointCoordinate {
                    x: terminal.cursor_x()?,
                    y: terminal.cursor_y()?.into(),
                };
                if !screen_only {
                    let cell = terminal.grid_ref(Point::Active(cursor))?;
                    cursor = terminal
                        .point_from_grid_ref(&cell, PointSpace::Screen)?
                        .ok_or(ExportError::Cursor)?;
                }

                // Ghostty selections include both endpoints. With a pending wrap,
                // the cursor still sits on the last character the program wrote.
                if !terminal.is_cursor_pending_wrap()? {
                    if cursor.x > 0 {
                        cursor.x -= 1;
                    } else if cursor.y > 0 {
                        cursor.y -= 1;
                        cursor.x = terminal.cols()?.saturating_sub(1);
                    } else {
                        return Ok(Vec::new());
                    }
                }

                let point = if screen_only {
                    Point::Active
                } else {
                    Point::Screen
                };
                Some((point(origin), point(cursor)))
            }
        };

        let selection;
        if let Some((start, end)) = bounds {
            selection = Selection::new(terminal.grid_ref(start)?, terminal.grid_ref(end)?, false);
            options = options.with_selection(&selection);
        }

        export::<LIMIT>(|bytes| Formatter::new(terminal, options)?.format_to(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellSize, GridSize};
    use anyhow::Result;

    #[test]
    fn a_capture_fits_exactly_or_fails_without_truncation() -> Result<()> {
        let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        drop(engine.feed("a台".as_bytes()));
        let range = CaptureRange::ToCursor { screen_only: true };
        assert_eq!(
            engine.capture::<4>(CaptureFormat::Text, range)?,
            "a台".as_bytes()
        );
        assert_eq!(
            engine.capture::<3>(CaptureFormat::Text, range),
            Err(ExportError::Limit)
        );
        assert_eq!(
            engine.capture::<4>(CaptureFormat::Text, range)?,
            "a台".as_bytes()
        );
        Ok(())
    }
}
