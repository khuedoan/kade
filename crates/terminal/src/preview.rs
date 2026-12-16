use crate::terminal_link::{self, FILE_URI_BUFFER};
use crate::{Emulator, Result};
use ghostty_vt::error::Error;
use ghostty_vt::screen::CellWide;
use ghostty_vt::terminal::{Point, PointCoordinate};
use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::iter;

const PATH_WORD_WINDOW: usize = 8;

/// One possible file target, with evidence combined from all visible occurrences.
#[derive(Debug, PartialEq, Eq)]
pub struct PreviewCandidate {
    /// The displayed path or decoded link target. The host resolves relative paths.
    pub path: String,
    /// The pointer covers this path or its link label, including the second cell of a wide
    /// character.
    pub pointed: bool,
    /// At least one occurrence is an OSC 8 file link.
    pub explicit: bool,
}

struct LocatedCandidate {
    position: (u32, usize),
    pointed: bool,
    explicit: bool,
}

impl Emulator {
    /// Find distinct file candidates in viewport order for a preview request.
    /// The pointer is a zero-based viewport (column, row).
    ///
    /// # Errors
    /// Fails if the terminal cannot read the viewport cells or their link data.
    pub fn preview_candidates(
        &mut self,
        pointer: Option<(u16, u16)>,
    ) -> Result<Vec<PreviewCandidate>> {
        let columns = self.dimensions.columns;
        let rows = self.visible_rows()?;
        let terminal = self.term.get();

        let mut candidates = HashMap::<String, LocatedCandidate>::new();
        let mut record = |path: String, position, pointed, explicit| {
            candidates
                .entry(path)
                .and_modify(|candidate| {
                    candidate.position = candidate.position.min(position);
                    candidate.pointed |= pointed;
                    candidate.explicit |= explicit;
                })
                .or_insert(LocatedCandidate {
                    position,
                    pointed,
                    explicit,
                });
        };

        let mut line = String::new();
        let mut line_row = rows.start;
        let mut pointer_offset = None;
        let mut last_uri = Vec::new();
        let mut uri = [0; FILE_URI_BUFFER];
        let mut graphemes = ['\0'; 32];
        let mut clipped_start = false;

        for y in rows.clone() {
            let row = u16::try_from(y - rows.start)?;
            let cell_at = |x| terminal.grid_ref(Point::Screen(PointCoordinate { x, y }));
            let row_info = cell_at(0)?.row()?;
            if row == 0 {
                clipped_start = row_info.is_wrap_continuation()?;
            }
            let has_links = row_info.has_hyperlink()?;

            for column in 0..columns {
                let grid = cell_at(column)?;
                let cell = grid.cell()?;
                let wide = cell.wide()?;
                if matches!(wide, CellWide::SpacerHead | CellWide::SpacerTail) {
                    continue;
                }

                let under_pointer = pointer == Some((column, row))
                    || (wide == CellWide::Wide
                        && column + 1 < columns
                        && pointer == Some((column + 1, row)));

                if has_links && cell.has_hyperlink()? {
                    match grid.hyperlink_uri(&mut uri) {
                        Ok(length) => {
                            let uri = &uri[..length];
                            if under_pointer || uri != last_uri.as_slice() {
                                last_uri.clear();
                                last_uri.extend_from_slice(uri);

                                if let Some(path) = str::from_utf8(uri)
                                    .ok()
                                    .and_then(terminal_link::path_from_file_uri)
                                {
                                    record(path, (line_row, line.len()), under_pointer, true);
                                }
                            }
                        }
                        Err(Error::OutOfSpace { .. }) => last_uri.clear(),
                        Err(error) => return Err(error.into()),
                    }

                    line.push('\t');
                    continue;
                }

                last_uri.clear();
                if under_pointer {
                    pointer_offset = Some(line.len());
                }

                match grid.graphemes(&mut graphemes) {
                    Ok(0) => line.push(' '),
                    Ok(length) => line.extend(&graphemes[..length]),
                    Err(Error::OutOfSpace { .. }) => line.push('\0'),
                    Err(error) => return Err(error.into()),
                }
            }

            let wrapped = row_info.is_wrapped()?;
            if wrapped && y + 1 < rows.end {
                continue;
            }

            plain_paths(&line, |start, end, path| {
                if (clipped_start && start == 0) || (wrapped && end == line.len()) {
                    return;
                }

                let under_pointer =
                    pointer_offset.is_some_and(|offset| (start..end).contains(&offset));
                record(path.to_owned(), (line_row, start), under_pointer, false);
            });

            line.clear();
            pointer_offset = None;
            clipped_start = false;
            line_row = y + 1;
        }

        Ok(viewport_order(candidates))
    }
}

fn viewport_order(candidates: HashMap<String, LocatedCandidate>) -> Vec<PreviewCandidate> {
    let mut candidates: Vec<_> = candidates.into_iter().collect();
    candidates.sort_unstable_by_key(|(path, candidate)| (candidate.position, Reverse(path.len())));

    candidates
        .into_iter()
        .map(|(path, candidate)| PreviewCandidate {
            path,
            pointed: candidate.pointed,
            explicit: candidate.explicit,
        })
        .collect()
}

fn plain_paths(line: &str, mut record: impl FnMut(usize, usize, &str)) {
    let mut joinable = VecDeque::new();
    let mut previous_end = 0;
    let line_start = line.len() - line.trim_start().len();

    for PathWord {
        start,
        path,
        quoted,
    } in path_words(line)
    {
        let end = start + path.len();
        if quoted
            || line.get(previous_end..start) != Some(" ")
            || is_rooted(path)
            || (path.starts_with('.') && !has_extension(path))
        {
            joinable.clear();
        }

        let extension = has_extension(path);
        for &first in &joinable {
            let combined = &line[first..end];
            if (extension
                || combined.contains('/')
                || (first == line_start && line[end..].trim().is_empty()))
                && is_plain_file_path(combined, false)
            {
                record(first, end, combined);
            }
        }

        if is_plain_file_path(path, quoted) {
            record(start, end, path);
        }

        if quoted {
            joinable.clear();
        } else {
            joinable.push_back(start);
            if joinable.len() == PATH_WORD_WINDOW {
                joinable.pop_front();
            }
        }
        previous_end = end;
    }
}

struct PathWord<'line> {
    start: usize,
    path: &'line str,
    quoted: bool,
}

fn path_words(line: &str) -> impl Iterator<Item = PathWord<'_>> {
    let mut rest = line;

    iter::from_fn(move || {
        loop {
            let token = rest.trim_start();
            if token.is_empty() {
                return None;
            }

            let value = token.trim_start_matches(['(', '[', '{', '<']);
            let (path, quoted) = if let Some(quote @ ('\'' | '"' | '`')) = value.chars().next() {
                let contents = &value[1..];
                let Some((path, tail)) = contents.split_once(quote) else {
                    rest = contents;
                    continue;
                };

                let (suffix, next) = split_word(tail);
                rest = next;
                if !without_location(suffix).is_empty() {
                    continue;
                }
                (path, true)
            } else {
                let (word, next) = split_word(value);
                rest = next;
                (without_location(word), false)
            };

            if !path.is_empty() {
                return Some(PathWord {
                    start: line.len() - value.len() + usize::from(quoted),
                    path,
                    quoted,
                });
            }
        }
    })
}

fn split_word(value: &str) -> (&str, &str) {
    value.split_once(char::is_whitespace).unwrap_or((value, ""))
}

fn without_location(token: &str) -> &str {
    let token = token.trim_end_matches([')', ']', '}', '>', ',', '.', ':', ';']);
    if let Some((path, location)) = token.rsplit_once('(')
        && location.split(',').all(is_decimal)
    {
        return path;
    }

    let mut path = token;
    for _ in 0..2 {
        if let Some((prefix, line)) = path.rsplit_once(':')
            && is_decimal(line)
        {
            path = prefix;
        }
    }

    path
}

fn is_decimal(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_rooted(path: &str) -> bool {
    ["/", "./", "../", "~/"]
        .iter()
        .any(|&prefix| path.starts_with(prefix))
}

fn has_extension(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.')
        .is_some_and(|(stem, suffix)| !stem.is_empty() && !suffix.is_empty())
}

fn is_plain_file_path(path: &str, quoted: bool) -> bool {
    if path.len() > 4096
        || path.starts_with(['-', ' '])
        || path.starts_with("//")
        || path.starts_with("www.")
        || path.starts_with('$')
        || path.contains(':')
        || path.chars().any(char::is_control)
        || (!quoted
            && path.contains([
                '`', '$', '@', '|', '&', ';', '<', '>', '=', '?', '*', '#', '"', '\'', '(', ')',
                '[', ']', '{', '}',
            ]))
    {
        return false;
    }

    let name = path.rsplit('/').next().unwrap_or_default();
    if matches!(name, "" | "." | "..") {
        return false;
    }

    path.contains('/') || name.chars().any(char::is_alphabetic)
}
