//! Recognize explicit terminal links and plain web URLs in the viewport.

use crate::Emulator;
use ghostty_vt::screen::CellWide;
use ghostty_vt::selection::{FormatOptions, SelectWordOptions};
use ghostty_vt::terminal::{Point, PointCoordinate, PointSpace};
use std::str;

pub(super) fn is_absolute_file_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 4096
        && !path.chars().any(char::is_control)
        && path
            .rsplit('/')
            .next()
            .is_some_and(|name| !matches!(name, "" | "." | ".."))
}

pub(super) fn path_from_file_uri(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    let path = path.strip_prefix("localhost").unwrap_or(path);
    let path = decode_file_path(path)?;
    is_absolute_file_path(&path).then_some(path)
}

pub(super) fn decode_file_path(path: &str) -> Option<String> {
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return None;
    }

    let mut input = path.bytes();
    let mut decoded = Vec::with_capacity(path.len());
    while let Some(byte) = input.next() {
        decoded.push(if byte == b'%' {
            let high = char::from(input.next()?).to_digit(16)?;
            let low = char::from(input.next()?).to_digit(16)?;
            u8::try_from((high << 4) | low).ok()?
        } else {
            byte
        });
    }

    String::from_utf8(decoded).ok()
}

/// A link target that the terminal can open at the pointer.
#[derive(Debug, PartialEq, Eq)]
pub enum TerminalLink {
    /// An absolute path on the terminal host, decoded from a file URI.
    File(String),
    /// An HTTP or HTTPS address for the browser.
    Web(String),
}

impl TerminalLink {
    fn from_uri(uri: &str) -> Option<Self> {
        if let Some(path) = path_from_file_uri(uri) {
            return Some(Self::File(path));
        }

        let (scheme, target) = uri.split_once("://")?;
        let authority = target.split(['/', '?', '#']).next()?;
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || authority.is_empty()
            || authority.contains('@')
            || uri.contains('\\')
            || uri.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return None;
        }

        Some(Self::Web(uri.to_owned()))
    }
}

pub(super) const FILE_URI_BUFFER: usize = 3 * 4096 + 16;

impl Emulator {
    /// Look up an OSC 8 link or a plain web address at a zero-based viewport cell. Plain file
    /// paths are available only through the preview picker.
    pub fn link_at(&mut self, col: u16, row: u16) -> Option<TerminalLink> {
        if col >= self.dimensions.columns {
            return None;
        }

        let rows = self.visible_rows().ok()?;
        let y = rows.clone().nth(usize::from(row))?;
        let point = PointCoordinate { x: col, y };
        let terminal = self.term.get();
        let cell = terminal.grid_ref(Point::Screen(point)).ok()?;
        if cell.cell().ok()?.wide().ok()? == CellWide::SpacerHead {
            return None;
        }

        let mut uri = [0; FILE_URI_BUFFER];
        if let Ok(length) = cell.hyperlink_uri(&mut uri)
            && length > 0
        {
            return TerminalLink::from_uri(str::from_utf8(uri.get(..length)?).ok()?);
        }

        let word = terminal
            .select_word(
                SelectWordOptions::new(cell)
                    .with_boundary_codepoints(&[' ', '\t', '<', '>', '"', '\'', '`', '|']),
            )
            .ok()??;

        let start = terminal
            .point_from_grid_ref(&word.start(), PointSpace::Screen)
            .ok()??;
        let end = terminal
            .point_from_grid_ref(&word.end(), PointSpace::Screen)
            .ok()??;
        if !rows.contains(&start.y)
            || !rows.contains(&end.y)
            || (start.x == 0 && word.start().row().ok()?.is_wrap_continuation().ok()?)
            || (end.x + 1 == self.dimensions.columns && word.end().row().ok()?.is_wrapped().ok()?)
        {
            return None;
        }

        let bytes = terminal
            .format_selection_alloc(FormatOptions::new().with_selection(&word).with_unwrap(true))
            .ok()??;
        let token = str::from_utf8(&bytes).ok()?;
        let text = token.trim_start_matches(['(', '[', '{']);
        let url = text.trim_end_matches([')', ']', '}', ',', '.', ';']);

        let position = |cell: PointCoordinate| {
            (cell.y - rows.start) as usize * usize::from(self.dimensions.columns)
                + usize::from(cell.x)
        };
        let first = position(start) + (token.len() - text.len());
        let last = position(end).checked_sub(text.len() - url.len())?;
        if !(first..=last).contains(&position(point)) {
            return None;
        }

        match TerminalLink::from_uri(url)? {
            link @ TerminalLink::Web(_) => Some(link),
            TerminalLink::File(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GridSize;
    use anyhow::Result;

    #[test]
    fn blank_space_outside_the_grid_cannot_open_an_edge_link() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.resize(GridSize {
            columns: 4,
            rows: 2,
        })?;
        emulator.feed(b"\x1b[2;4H\x1b]8;;https://example.org/\x07x\x1b]8;;\x07");

        assert!(emulator.link_at(3, 1).is_some());
        assert_eq!(emulator.link_at(4, 1), None);
        assert_eq!(emulator.link_at(3, 2), None);

        Ok(())
    }

    #[test]
    fn link_click_recognizes_a_plain_web_address_without_enabling_plain_file_paths() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.resize(GridSize {
            columns: 80,
            rows: 3,
        })?;
        emulator.feed(b"Listening on http://localhost:3000/log?x=2, file:///tmp/test");

        assert_eq!(
            emulator.link_at(18, 0),
            Some(TerminalLink::Web("http://localhost:3000/log?x=2".into()))
        );
        assert_eq!(emulator.link_at(12, 0), None);
        assert_eq!(emulator.link_at(50, 0), None);

        Ok(())
    }

    #[test]
    fn only_web_links_can_open_in_the_browser() -> Result<()> {
        let mut emulator = Emulator::try_new()?;

        for uri in ["https://example.org/doc#part", "http://localhost:8080/"] {
            emulator.feed(format!("\r\x1b]8;;{uri}\x07web\x1b]8;;\x07").as_bytes());
            assert_eq!(emulator.link_at(0, 0), Some(TerminalLink::Web(uri.into())));
            emulator.start_selection(0, 0, true)?;
            assert_eq!(emulator.selected_file_path()?, None);
            emulator.clear_selection()?;
        }

        for uri in [
            "javascript:alert(1)",
            "data:text/html,hello",
            "file://host/a",
            "https:///x",
            "https://a@b",
            "http://a\nb",
        ] {
            assert_eq!(TerminalLink::from_uri(uri), None, "{uri}");
        }

        Ok(())
    }

    #[test]
    fn a_wrapped_url_has_the_same_target_on_each_row() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 15,
            rows: 4,
        })?;
        terminal.feed(b"(https://example.invalid/x),\r\ncontinued");

        let url = "https://example.invalid/x";
        assert_eq!(terminal.link_at(14, 0), Some(TerminalLink::Web(url.into())));
        assert_eq!(terminal.link_at(0, 1), Some(TerminalLink::Web(url.into())));
        assert_eq!(terminal.link_at(0, 0), None);
        assert_eq!(terminal.link_at(11, 1), None);
        assert_eq!(terminal.link_at(0, 2), None);

        Ok(())
    }

    #[test]
    fn wide_wrap_padding_is_not_a_link_cell() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 20,
            rows: 3,
        })?;
        terminal.feed(" https://a.invalid/界".as_bytes());
        let url = "https://a.invalid/界";
        assert_eq!(terminal.link_at(1, 0), Some(TerminalLink::Web(url.into())));
        assert_eq!(terminal.link_at(0, 1), Some(TerminalLink::Web(url.into())));
        assert_eq!(terminal.link_at(19, 0), None);
        Ok(())
    }

    #[test]
    fn selecting_an_osc_link_offers_its_decoded_host_local_path() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.feed(b"\x1b]8;;file:///tmp/build%20report.txt\x1b\\artifact\x1b]8;;\x1b\\ x");

        emulator.start_selection(0, 0, true)?;
        assert_eq!(emulator.copy_selection()?.as_deref(), Some("artifact"));
        assert_eq!(
            emulator.selected_file_path()?.as_deref(),
            Some("/tmp/build report.txt"),
        );

        assert!(emulator.extend_selection(9, 0)?);
        assert!(emulator.selected_file_path()?.is_none());

        for url in [
            "file://other-host/tmp/report",
            "https://example.org/file",
            "file:///tmp/a%00b",
        ] {
            assert!(path_from_file_uri(url).is_none(), "{url}");
        }

        assert_eq!(
            path_from_file_uri("file://localhost/tmp/report%23one").as_deref(),
            Some("/tmp/report#one"),
        );

        Ok(())
    }
}
