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

#[cfg(test)]
mod tests {
    use super::{Change, Edit, EditKind, HistoryStep, Motion, Privacy, Query, Selection};

    impl Query {
        fn apply(&mut self, edit: Edit<'_>) -> bool {
            match self.edit(edit) {
                Some(Change::Replace { range, text, kind }) => {
                    self.replace(range, &text, kind, Privacy::Normal)
                }
                Some(Change::Restored) => true,
                None => false,
            }
        }

        fn insert(&mut self, text: &str) -> bool {
            self.apply(Edit::Commit { range: None, text })
        }
    }

    #[test]
    fn arrows_collapse_a_selection_and_shift_keeps_its_original_anchor() {
        let mut query = Query::from("A👩‍💻e\u{301}Z".to_owned());
        query.select_all();
        query.move_cursor(Motion::Left, Selection::Collapse);
        assert_eq!(query.selection(), 0..0);

        query.move_cursor(Motion::Right, Selection::Extend);
        query.move_cursor(Motion::Right, Selection::Extend);
        assert_eq!(query.selected_text(), "A👩‍💻");
        query.move_cursor(Motion::Left, Selection::Extend);
        assert_eq!(query.selected_text(), "A");

        query.move_cursor(Motion::End, Selection::Extend);
        query.move_cursor(Motion::Right, Selection::Collapse);
        assert!(query.selection().is_empty());
        assert_eq!(query.cursor(), query.as_str().len());
        assert!(!query.apply(Edit::Delete(Motion::Right)));
    }

    #[test]
    fn pointer_and_keyboard_share_grapheme_boundaries() {
        let mut query = Query::from("A👩‍💻e\u{301}Z".to_owned());
        query.move_cursor(Motion::At(2), Selection::Collapse);
        assert_eq!(query.cursor(), "A👩‍💻".len());

        query.move_cursor(Motion::At(0), Selection::Extend);
        assert_eq!(query.selected_text(), "A👩‍💻");
        assert!(query.apply(Edit::Delete(Motion::Right)));
        assert_eq!(query.as_str(), "e\u{301}Z");
        assert!(!query.apply(Edit::Delete(Motion::Left)));

        query.move_cursor(Motion::At(usize::MAX), Selection::Collapse);
        query.move_cursor(Motion::Start, Selection::Extend);
        assert_eq!(query.selected_text(), "e\u{301}Z");
        assert!(query.apply(Edit::Delete(Motion::Left)));
        assert!(query.is_empty());
    }

    #[test]
    fn word_selection_keeps_a_prepend_character_with_its_grapheme() {
        let mut query = Query::from("a\u{604}界".to_owned());
        query.apply(Edit::PressWord("a\u{604}".len()));
        assert_eq!(query.selected_text(), "\u{604}界");
        query.move_cursor(Motion::PreviousWord, Selection::Collapse);
        assert_eq!(query.cursor(), 1);
        query.move_cursor(Motion::WordEnd, Selection::Collapse);
        assert_eq!(query.cursor(), query.as_str().len());
    }

    #[test]
    fn cutting_without_a_selection_cannot_remove_the_next_character() {
        let mut query = Query::from("World".to_owned());
        query.move_cursor(Motion::Start, Selection::Collapse);
        assert!(!query.apply(Edit::Cut));
        assert_eq!(query.as_str(), "World");

        query.move_cursor(Motion::Right, Selection::Extend);
        assert!(query.apply(Edit::Cut));
        assert_eq!(query.as_str(), "orld");
    }

    #[test]
    fn edits_can_join_graphemes_across_the_cursor() {
        let mut query = Query::from("👩💻".to_owned());
        query.move_cursor(Motion::Left, Selection::Collapse);
        assert!(query.insert("\u{200d}"));
        assert_eq!(query.as_str(), "👩‍💻");
        assert_eq!(query.cursor(), query.as_str().len());
        assert!(query.apply(Edit::History(HistoryStep::Undo)));
        assert_eq!(query.as_str(), "👩💻");
        assert_eq!(query.cursor(), "👩".len());
        assert!(query.apply(Edit::History(HistoryStep::Redo)));
        assert_eq!(query.as_str(), "👩‍💻");
        assert_eq!(query.cursor(), query.as_str().len());

        let mut query = Query::from("🇫x🇷".to_owned());
        query.move_cursor(Motion::Left, Selection::Collapse);
        assert!(query.apply(Edit::Delete(Motion::Left)));
        assert_eq!(query.as_str(), "🇫🇷");
        assert_eq!(query.cursor(), query.as_str().len());
        assert!(query.apply(Edit::Delete(Motion::Left)));
        assert!(query.is_empty());
    }

    #[test]
    fn typing_at_a_new_position_starts_a_group_and_preserves_the_selection() {
        use HistoryStep::{Redo, Undo};

        let mut query = Query::default();
        for text in ["a", " ", "猫", "!"] {
            assert!(query.insert(text));
        }
        query.move_cursor(Motion::Left, Selection::Collapse);
        assert!(query.insert("x"));
        assert!(query.insert("y"));
        assert!(query.apply(Edit::History(Undo)));
        assert_eq!(query.as_str(), "a 猫!");
        assert_eq!(query.cursor(), "a 猫".len());

        query.move_cursor(Motion::Left, Selection::Extend);
        assert!(query.insert("a"));
        assert!(query.insert("b"));
        assert!(!query.apply(Edit::History(Redo)));
        assert!(query.apply(Edit::History(Undo)));
        assert_eq!(query.selected_text(), "猫");
        assert_eq!(query.cursor(), 2);
        assert!(query.apply(Edit::History(Undo)));
        assert!(query.is_empty());
    }

    #[test]
    fn backspace_and_a_committed_mark_continue_typing_at_the_caret() {
        use HistoryStep::{Redo, Undo};

        let mut query = Query::from("猫a".to_owned());
        assert!(query.apply(Edit::Delete(Motion::Left)));
        assert!(query.apply(Edit::Delete(Motion::Left)));
        assert!(query.insert("b"));
        assert!(query.insert("c"));
        assert!(query.apply(Edit::Delete(Motion::Left)));
        query.apply(Edit::Mark {
            range: None,
            text: "に",
            selection: None,
        });
        assert!(!query.apply(Edit::History(Undo)));
        assert!(query.insert("日"));
        assert_eq!(query.as_str(), "b日");
        assert!(query.apply(Edit::History(Undo)));
        assert_eq!(query.as_str(), "猫a");
        assert!(query.apply(Edit::History(Redo)));
        assert_eq!(query.as_str(), "b日");
        assert!(query.insert("x"));
        assert!(query.apply(Edit::History(Undo)));
        assert_eq!(query.as_str(), "b日");
    }

    #[test]
    fn typing_starts_a_new_step_before_the_group_exceeds_the_byte_limit() {
        use HistoryStep::{Redo, Undo};

        let mut query = Query::default();
        let first = "é".repeat(4095);
        assert!(query.insert(&first));
        assert!(query.insert("é"));
        assert!(query.insert("猫"));
        assert!(query.apply(Edit::History(Undo)));
        assert_eq!(query.as_str().len(), 8192);
        assert!(query.apply(Edit::History(Undo)));
        assert!(query.is_empty());
        assert!(query.apply(Edit::History(Redo)));
        assert!(query.replace(
            query.selection(),
            "private",
            EditKind::Typing,
            Privacy::Private
        ));
        assert!(!query.apply(Edit::History(Undo)));
        assert!(!query.apply(Edit::History(Redo)));
    }

    #[test]
    fn history_limits_both_steps_and_replaced_bytes() {
        use HistoryStep::{Redo, Undo};

        let mut query = Query::default();
        for _ in 0..65 {
            assert!(query.apply(Edit::Paste("a".into())));
        }
        for _ in 0..64 {
            assert!(query.apply(Edit::History(Undo)));
        }
        assert!(!query.apply(Edit::History(Undo)));
        assert_eq!(query.as_str(), "a");
        assert!(query.apply(Edit::History(Redo)));
        assert_eq!(query.as_str(), "aa");

        let large = "x".repeat(8193);
        assert!(query.insert(&large));
        assert!(!query.apply(Edit::History(Undo)));
        assert!(!query.apply(Edit::History(Redo)));
        assert!(query.insert("y"));
        assert!(query.apply(Edit::History(Undo)));
        query.select_all();
        assert!(query.apply(Edit::Cut));
        assert!(!query.apply(Edit::History(Undo)));
        assert!(query.is_empty());
    }

    #[test]
    fn edit_at_the_caret() {
        let mut query = Query::from("Editor".to_owned());
        query.move_cursor(Motion::Start, Selection::Collapse);
        query.insert("Project ");
        assert_eq!(query.as_str(), "Project Editor");

        query.move_cursor(Motion::End, Selection::Collapse);
        query.move_cursor(Motion::Left, Selection::Collapse);
        assert!(query.apply(Edit::Delete(Motion::Right)));
        query.insert("s");
        assert_eq!(query.as_str(), "Project Editos");
    }

    #[test]
    fn replace_selection_without_splitting_graphemes() {
        let mut query = Query::from("A👩‍💻e\u{301}Z".to_owned());
        query.move_cursor(Motion::Left, Selection::Collapse);
        query.move_cursor(Motion::Left, Selection::Extend);
        query.move_cursor(Motion::Left, Selection::Extend);
        assert_eq!(query.selected_text(), "👩‍💻e\u{301}");

        query.insert("界");
        assert_eq!(query.as_str(), "A界Z");

        assert!(query.apply(Edit::Delete(Motion::Left)));
        assert_eq!(query.as_str(), "AZ");
    }
}
