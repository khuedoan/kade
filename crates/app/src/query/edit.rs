use super::{HistoryStep, Motion, Query, Selection};
use crate::platform::text::utf16_byte_range;
use std::borrow::Cow;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation as _;

pub(crate) enum Drag {
    Characters,
    Words(Range<usize>),
}

pub(crate) enum Edit<'a> {
    Move(Motion, Selection),
    Press(usize, Selection),
    PressWord(usize),
    Drag(usize),
    Release,
    SelectAll,
    Select(Range<usize>),
    Delete(Motion),
    Cut,
    Paste(String),
    History(HistoryStep),
    Commit {
        range: Option<Range<usize>>,
        text: &'a str,
    },
    Mark {
        range: Option<Range<usize>>,
        text: &'a str,
        selection: Option<Range<usize>>,
    },
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditKind {
    Typing,
    Paste,
    Delete,
}

pub(crate) enum Change<'a> {
    Replace {
        range: Range<usize>,
        text: Cow<'a, str>,
        kind: EditKind,
    },
    Restored,
}

pub(super) struct Composition {
    text: String,
    marked: Range<usize>,
    pub(super) selection: Range<usize>,
    original: Range<usize>,
}

impl Query {
    pub(crate) fn display(&self) -> &str {
        self.composition
            .as_ref()
            .map_or(&self.text, |mark| &mark.text)
    }

    pub(crate) fn marked_range(&self) -> Option<Range<usize>> {
        self.composition.as_ref().map(|mark| mark.marked.clone())
    }

    pub(crate) fn visible_selection(&self) -> Range<usize> {
        self.composition
            .as_ref()
            .map_or_else(|| self.selection(), |mark| mark.selection.clone())
    }

    pub(crate) fn edit<'a>(&mut self, edit: Edit<'a>) -> Option<Change<'a>> {
        if !matches!(edit, Edit::Drag(_)) {
            self.drag = None;
        }
        match edit {
            Edit::History(step) => return self.restore(step).then_some(Change::Restored),
            Edit::Move(motion, selection) => self.move_cursor(motion, selection),
            Edit::Press(index, selection) => {
                self.move_cursor(Motion::At(index), selection);
                self.drag = Some(Drag::Characters);
            }
            Edit::PressWord(index) => {
                self.composition = None;
                let word = self.word_at(index);
                self.anchor = word.start;
                self.cursor = word.end;
                self.drag = Some(Drag::Words(word));
            }
            Edit::Drag(index) => self.extend_drag(index),
            Edit::Release => (),
            Edit::SelectAll => self.select_all(),
            Edit::Select(range) => {
                let bytes = utf16_byte_range(self.display(), range)?;
                if let Some(mark) = &mut self.composition {
                    mark.selection = bytes;
                } else {
                    self.move_cursor(Motion::At(bytes.start), Selection::Collapse);
                    self.move_cursor(Motion::At(bytes.end), Selection::Extend);
                }
            }
            Edit::Cancel => self.composition = None,
            Edit::Mark {
                range,
                text,
                selection,
            } => self.mark(range, text, selection),
            Edit::Commit { range, text } => return self.commit(range, text),
            Edit::Paste(text) => {
                self.composition = None;
                return Some(Change::Replace {
                    range: self.selection(),
                    text: text.into(),
                    kind: EditKind::Paste,
                });
            }
            Edit::Cut | Edit::Delete(_) => {
                self.composition = None;
                let mut range = self.selection();
                if range.is_empty()
                    && let Edit::Delete(motion) = edit
                {
                    let to = self.destination(motion);
                    range = self.cursor.min(to)..self.cursor.max(to);
                }
                return (!range.is_empty()).then_some(Change::Replace {
                    range,
                    text: "".into(),
                    kind: if matches!(edit, Edit::Delete(Motion::Left)) {
                        EditKind::Typing
                    } else {
                        EditKind::Delete
                    },
                });
            }
        }
        None
    }

    fn word_at(&self, index: usize) -> Range<usize> {
        self.text
            .split_word_bound_indices()
            .find(|(start, word)| index < start + word.len())
            .map_or(self.text.len()..self.text.len(), |(start, word)| {
                self.floor_boundary(start)..self.ceil_boundary(start + word.len())
            })
    }

    fn extend_drag(&mut self, index: usize) {
        match &self.drag {
            Some(Drag::Characters) => self.move_cursor(Motion::At(index), Selection::Extend),
            Some(Drag::Words(start)) => {
                let word = self.word_at(index);
                if word.start < start.start {
                    self.anchor = start.end;
                    self.cursor = word.start;
                } else {
                    self.anchor = start.start;
                    self.cursor = word.end;
                }
            }
            None => (),
        }
    }

    fn replacement_range(&self, range: Option<Range<usize>>) -> Option<Range<usize>> {
        range.map_or_else(
            || Some(self.marked_range().unwrap_or_else(|| self.selection())),
            |range| utf16_byte_range(self.display(), range),
        )
    }

    fn mark(&mut self, range: Option<Range<usize>>, text: &str, selection: Option<Range<usize>>) {
        if text.is_empty() {
            self.composition = None;
            return;
        }
        let Some(range) = self.replacement_range(range) else {
            return;
        };
        if text.chars().any(char::is_control) {
            return;
        }

        let selection = selection
            .and_then(|range| utf16_byte_range(text, range))
            .unwrap_or(text.len()..text.len());
        let mark = self.composition.get_or_insert_with(|| Composition {
            text: self.text.clone(),
            marked: range.clone(),
            selection: range.clone(),
            original: range.clone(),
        });
        let start = range.start;
        mark.replace(self.text.len(), range, text);
        mark.marked = start..start + text.len();
        mark.selection = start + selection.start..start + selection.end;
    }

    fn commit<'a>(&mut self, range: Option<Range<usize>>, text: &'a str) -> Option<Change<'a>> {
        if text.is_empty() && (self.composition.is_some() || range.is_none()) {
            self.composition = None;
            return None;
        }

        let range = self.replacement_range(range)?;
        let Some(mut mark) = self.composition.take() else {
            return Some(Change::Replace {
                range,
                text: Cow::Borrowed(text),
                kind: EditKind::Typing,
            });
        };
        mark.replace(self.text.len(), range, text);
        let end = mark.text.len() - (self.text.len() - mark.original.end);
        Some(Change::Replace {
            text: mark.text[mark.original.start..end].to_owned().into(),
            range: mark.original,
            kind: EditKind::Typing,
        })
    }
}

impl Composition {
    fn replace(&mut self, original_len: usize, range: Range<usize>, text: &str) {
        // A platform range addresses the visible document, including the previous mark.
        let suffix = (self.text.len() - range.end).min(original_len - self.original.end);
        self.original = self.original.start.min(range.start)..original_len - suffix;
        self.text.replace_range(range, text);
    }
}
