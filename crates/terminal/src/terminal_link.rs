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
