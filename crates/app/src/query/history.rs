use super::{EditKind, Privacy, Query};
use std::collections::VecDeque;
use std::ops::Range;

const MAX_STEPS: usize = 64;
const MAX_SPAN: usize = 8 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum HistoryStep {
    Undo,
    Redo,
}

#[derive(Default)]
pub(super) struct History {
    steps: VecDeque<Revision>,
    applied: usize,
    typing: bool,
}

struct Revision {
    range: Range<usize>,
    text: String,
    cursor: usize,
    anchor: usize,
}

impl Revision {
    fn extend(&mut self, text: &str, range: &Range<usize>, inserted: usize) -> bool {
        if range.end != self.range.end {
            return false;
        }
        let start = self.range.start.min(range.start);
        let end = range.start + inserted;
        let prefix = &text[start..self.range.start];
        if end - start > MAX_SPAN || prefix.len() + self.text.len() > MAX_SPAN {
            return false;
        }

        self.text.insert_str(0, prefix);
        self.range = start..end;
        true
    }
}

impl Query {
    pub(crate) const fn end_typing(&mut self) {
        self.history.typing = false;
    }

    fn inverse(&self, range: Range<usize>, inserted: usize) -> Revision {
        Revision {
            range: range.start..range.start + inserted,
            text: self.text[range].to_owned(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    pub(super) fn remember(
        &mut self,
        range: Range<usize>,
        inserted: usize,
        kind: EditKind,
        privacy: Privacy,
    ) {
        if privacy == Privacy::Private || range.len().max(inserted) > MAX_SPAN {
            self.history = History::default();
            return;
        }

        self.history.steps.truncate(self.history.applied);
        let continuing = self.history.typing;
        self.history.typing =
            kind == EditKind::Typing && (self.cursor == range.end || !self.selection().is_empty());
        if continuing
            && self.history.typing
            && let Some(last) = self.history.steps.back_mut()
            && last.extend(&self.text, &range, inserted)
        {
            return;
        }

        if self.history.steps.len() == MAX_STEPS {
            self.history.steps.pop_front();
        }
        self.history.steps.push_back(self.inverse(range, inserted));
        self.history.applied = self.history.steps.len();
    }

    pub(super) fn restore(&mut self, step: HistoryStep) -> bool {
        if self.is_composing() {
            return false;
        }
        let applied = self.history.applied;
        let (index, next) = match step {
            HistoryStep::Undo if applied > 0 => (applied - 1, applied - 1),
            HistoryStep::Redo if applied < self.history.steps.len() => (applied, applied + 1),
            _ => return false,
        };

        let revision = &self.history.steps[index];
        let inverse = self.inverse(revision.range.clone(), revision.text.len());
        self.text
            .replace_range(revision.range.clone(), &revision.text);
        self.cursor = revision.cursor;
        self.anchor = revision.anchor;
        self.history.steps[index] = inverse;
        self.history.applied = next;
        self.end_typing();
        true
    }
}
