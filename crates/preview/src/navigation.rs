//! Keep a file selection and its active view together across asynchronous updates.

use std::sync::Arc;

/// Move one file at a time without wrapping around.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Select the preceding file.
    Previous,
    /// Select the following file.
    Next,
}

/// Location of the displayed file in the list supplied by the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// Zero-based file index.
    pub index: usize,
    /// Total number of files.
    pub count: usize,
}

impl Position {
    fn neighbor(self, step: Step) -> Option<usize> {
        let target = match step {
            Step::Previous => self.index.checked_sub(1)?,
            Step::Next => self.index.checked_add(1)?,
        };
        (target < self.count).then_some(target)
    }
}

/// A file list and the view created for its selected path.
pub struct Selection<V> {
    paths: Arc<[Arc<str>]>,
    index: usize,
    /// State of this request, including any work to cancel when it closes.
    pub view: V,
}

impl<V> Selection<V> {
    /// Open the selected path. An invalid index starts no work.
    pub fn open(
        paths: Arc<[Arc<str>]>,
        index: usize,
        load: impl FnOnce(Arc<str>) -> V,
    ) -> Option<Self> {
        let view = load(Arc::clone(paths.get(index)?));
        Some(Self { paths, index, view })
    }

    /// Whether a control can move one file in this direction.
    pub fn can_step(&self, step: Step) -> bool {
        self.position().neighbor(step).is_some()
    }

    /// Replace the view, dropping its pending work. At an end, keep the current file.
    pub fn step(&mut self, step: Step, load: impl FnOnce(Arc<str>) -> V) -> bool {
        let Some(index) = self.position().neighbor(step) else {
            return false;
        };

        self.view = load(Arc::clone(&self.paths[index]));
        self.index = index;
        true
    }

    /// Path selected when the view was created.
    pub fn path(&self) -> &Arc<str> {
        &self.paths[self.index]
    }

    /// Location in the original list, even after the picker has closed.
    pub fn position(&self) -> Position {
        Position {
            index: self.index,
            count: self.paths.len(),
        }
    }
}
