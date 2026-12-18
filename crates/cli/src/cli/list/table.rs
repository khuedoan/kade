//! Write aligned table cells within the available stdout width.

use anyhow::Result;
use std::borrow::Cow;
use std::io::{self, Write as _};
use std::iter;
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

pub(super) fn print<const N: usize>(
    headings: [&str; N],
    rows: impl IntoIterator<Item = [String; N]>,
) -> Result<()> {
    let rows: Vec<_> = rows.into_iter().map(|row| row.map(safe_cell)).collect();
    let stdout = io::stdout();
    let width = terminal_width(&stdout)
        .filter(|&width| width > 0)
        .unwrap_or(80);
    let gap = if width >= 3 * N { "  " } else { " " };
    let columns = N.min(width.div_ceil(gap.len() + 1));
    let available = width - gap.len() * columns.saturating_sub(1);

    let mut widths = headings.map(str::len);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.width()).min(available);
        }
    }
    let mut minimum = headings.map(str::len);
    if minimum[..columns].iter().sum::<usize>() > available {
        minimum.fill(1);
    }
    let mut excess = widths[..columns]
        .iter()
        .sum::<usize>()
        .saturating_sub(available);
    while excess > 0 {
        let column = (0..columns)
            .filter(|&i| widths[i] > minimum[i])
            .max_by_key(|&i| (headings[i] == "LABEL", widths[i] - minimum[i]))
            .expect("at least one column can shrink");
        widths[column] -= 1;
        excess -= 1;
    }

    let mut stdout = stdout.lock();
    for row in iter::once(headings).chain(rows.iter().map(|row| row.each_ref().map(String::as_str)))
    {
        for (i, (&cell, &width)) in row.iter().zip(&widths).take(columns).enumerate() {
            let cell = clipped(cell, width);
            write!(stdout, "{cell}")?;
            if i + 1 < columns {
                let padding = width - cell.width();
                write!(stdout, "{:padding$}{gap}", "")?;
            }
        }
        writeln!(stdout)?;
    }
    Ok(stdout.flush()?)
}

fn safe_cell(cell: String) -> String {
    const fn display_control(c: char) -> bool {
        c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }

    if cell.contains(display_control) {
        cell.replace(display_control, "�")
    } else {
        cell
    }
}

fn clipped(cell: &str, width: usize) -> Cow<'_, str> {
    if cell.width() <= width {
        return cell.into();
    }
    let mut prefix = cell;
    let mut remaining = width - 1;
    for (index, character) in cell.char_indices() {
        let Some(next) = remaining.checked_sub(character.width().unwrap_or(0)) else {
            prefix = &cell[..index];
            break;
        };
        remaining = next;
    }

    while prefix.width() >= width {
        let (end, _) = prefix
            .char_indices()
            .next_back()
            .expect("prefix has display width");
        prefix = &prefix[..end];
    }
    format!("{prefix}…").into()
}

fn terminal_width(stdout: &io::Stdout) -> Option<usize> {
    use rustix::termios;

    let size = termios::tcgetwinsize(stdout).ok()?;
    Some(usize::from(size.ws_col))
}
