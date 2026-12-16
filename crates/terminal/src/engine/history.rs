//! Keep the end of the normal screen without allocating its full history.
use super::Engine;
use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::screen::Screen;
use std::collections::VecDeque;
use std::io::{self, Write};

#[derive(Default)]
struct Tail<const BYTES: usize>(VecDeque<u8>);

impl<const BYTES: usize> Write for Tail<BYTES> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let keep = &data[data.len().saturating_sub(BYTES)..];
        self.0
            .drain(..(self.0.len() + keep.len()).saturating_sub(BYTES));
        self.0.extend(keep);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Engine {
    /// Last complete UTF-8 text of the normal screen, with wrapped lines joined.
    /// An alternate screen contains temporary application content.
    #[must_use]
    pub fn scrollback<const BYTES: usize>(&self) -> Option<String> {
        let terminal = &self.inner;
        if terminal.active_screen().ok()? == Screen::Alternate {
            return None;
        }

        let mut tail = Tail::<BYTES>::default();
        Formatter::new(
            terminal,
            FormatterOptions::new()
                .with_format(Format::Plain)
                .with_unwrap(true)
                .with_trim(true),
        )
        .ok()?
        .format_to(&mut tail)
        .ok()?;

        let bytes = tail.0.make_contiguous();
        let start = bytes.iter().position(|b| b & 0xc0 != 0x80)?;
        let text = str::from_utf8(&bytes[start..]).ok()?.trim_end();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellSize, GridSize};

    #[test]
    fn skip_temporary_screens_and_keep_wrapped_lines_together() -> anyhow::Result<()> {
        let mut engine = Engine::try_new(
            GridSize {
                rows: 5,
                columns: 10,
            },
            CellSize::default(),
        )?;
        drop(engine.feed(b"this line wraps"));
        assert_eq!(
            engine.scrollback::<100>().as_deref(),
            Some("this line wraps")
        );
        drop(engine.feed(b"\x1b[?1049heditor"));
        assert!(engine.scrollback::<100>().is_none());
        drop(engine.feed(b"\x1b[?1049l"));
        assert_eq!(
            engine.scrollback::<100>().as_deref(),
            Some("this line wraps")
        );
        Ok(())
    }

    #[test]
    fn a_tail_never_starts_inside_a_character() -> anyhow::Result<()> {
        let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        drop(engine.feed("台end".as_bytes()));
        assert_eq!(engine.scrollback::<5>().as_deref(), Some("end"));
        Ok(())
    }

    #[test]
    fn a_tail_keeps_the_last_bytes_of_multiple_writes() {
        let mut tail = Tail::<8>::default();
        tail.write_all(b"discarded bytes").unwrap();
        tail.write_all(b"last").unwrap();
        assert_eq!(tail.0.make_contiguous(), b"yteslast");
    }
}
