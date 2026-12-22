//! Single-line text editing for desktop fields.
//! Cursor and anchor are byte offsets on extended grapheme boundaries.

mod edit;
mod history;

use self::edit::Composition;
pub(crate) use self::edit::{Change, Drag, Edit, EditKind};
use self::history::History;
pub(crate) use self::history::HistoryStep;
use std::iter;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use unicode_segmentation::UnicodeSegmentation as _;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Privacy {
    Normal,
    Private,
}

#[derive(Clone, Copy)]
pub(crate) enum Motion {
    Left,
    Right,
    PreviousWord,
    NextWord,
    WordEnd,
    Start,
    End,
    At(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Selection {
    Collapse,
    Extend,
}

impl Selection {
    pub(crate) const fn from_shift(shift: bool) -> Self {
        if shift { Self::Extend } else { Self::Collapse }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct InputSession(u64);

impl Default for InputSession {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Default)]
pub(crate) struct Query {
    text: String,
    cursor: usize,
    anchor: usize,
    drag: Option<Drag>,
    composition: Option<Composition>,
    history: History,
    session: InputSession,
}

impl From<String> for Query {
    fn from(text: String) -> Self {
        let cursor = text.len();
        Self {
            text,
            cursor,
            anchor: cursor,
            ..Self::default()
        }
    }
}

impl Query {
    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(crate) const fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    pub(crate) const fn session(&self) -> InputSession {
        self.session
    }

    pub(crate) fn blur(&mut self) {
        self.composition = None;
        self.drag = None;
        self.session = InputSession::default();
    }

    pub(crate) const fn drag(&self) -> Option<&Drag> {
        self.drag.as_ref()
    }

    pub(crate) fn cursor(&self) -> usize {
        self.composition
            .as_ref()
            .map_or(self.cursor, |mark| mark.selection.end)
    }

    pub(crate) fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    pub(crate) fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub(crate) fn select_all(&mut self) {
        self.composition = None;
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub(crate) fn move_cursor(&mut self, motion: Motion, selection: Selection) {
        self.composition = None;
        let range = self.selection();
        let collapse = selection == Selection::Collapse && !range.is_empty();
        self.cursor = match motion {
            Motion::Left if collapse => range.start,
            Motion::Right if collapse => range.end,
            _ => self.destination(motion),
        };
        if selection == Selection::Collapse {
            self.anchor = self.cursor;
        }
    }

    fn destination(&self, motion: Motion) -> usize {
        match motion {
            Motion::Left => self.floor_boundary(self.cursor.saturating_sub(1)),
            Motion::Right => self.ceil_boundary(self.cursor + 1),
            Motion::PreviousWord => self
                .text
                .unicode_word_indices()
                .rev()
                .find(|(index, _)| *index < self.cursor)
                .map_or(0, |(index, _)| self.floor_boundary(index)),
            Motion::NextWord | Motion::WordEnd => self
                .text
                .unicode_word_indices()
                .map(|(index, word)| {
                    if matches!(motion, Motion::WordEnd) {
                        index + word.len()
                    } else {
                        index
                    }
                })
                .find(|&index| index > self.cursor)
                .map_or(self.text.len(), |index| self.ceil_boundary(index)),
            Motion::Start => 0,
            Motion::End => self.text.len(),
            Motion::At(index) => self.ceil_boundary(index),
        }
    }

    pub(crate) fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        kind: EditKind,
        privacy: Privacy,
    ) -> bool {
        let changed = &self.text[range.clone()] != text;
        let position = range.start + text.len();
        if !self.selection().is_empty() {
            self.end_typing();
        }
        if changed {
            self.remember(range.clone(), text.len(), kind, privacy);
            self.text.replace_range(range, text);
        }

        // Inserting or removing text can join the graphemes on either side.
        self.move_cursor(Motion::At(position), Selection::Collapse);
        changed
    }

    fn boundaries(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .chain(iter::once(self.text.len()))
    }

    fn floor_boundary(&self, index: usize) -> usize {
        self.boundaries()
            .rev()
            .find(|&boundary| boundary <= index)
            .unwrap_or(0)
    }

    fn ceil_boundary(&self, index: usize) -> usize {
        self.boundaries()
            .find(|&boundary| boundary >= index)
            .unwrap_or(self.text.len())
    }
}
