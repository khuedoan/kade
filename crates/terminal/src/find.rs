//! Track one active search across output and copy-mode navigation.

use crate::{Emulator, Result};
use ghostty_vt::search::{Search, Status};
use ghostty_vt::terminal::{PointCoordinate, PointSpace, Terminal};

/// Direction through the terminal history, independent of the backend's match order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FindDirection {
    /// Toward the beginning of scrollback.
    Older,
    /// Toward the live prompt.
    #[default]
    Newer,
}

impl FindDirection {
    /// Reverse a repeated search without changing the saved direction.
    #[must_use]
    pub const fn reversed(self) -> Self {
        match self {
            Self::Older => Self::Newer,
            Self::Newer => Self::Older,
        }
    }

    fn step(self, search: &mut Search, terminal: &Terminal) -> Result<()> {
        // Ghostty numbers matches from newest to oldest.
        match self {
            Self::Older => search.select_next(terminal)?,
            Self::Newer => search.select_prev(terminal)?,
        };
        Ok(())
    }
}

/// Progress after scanning part of the terminal history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindProgress {
    /// Matches found so far.
    pub count: usize,
    /// Another scan is required before a match can be selected.
    pub pending: bool,
}

pub(super) struct Find {
    search: Search,
    pub(super) refresh: bool,
    selection: Selection,
}

#[derive(Clone, Copy)]
enum Selection {
    Copy,
    Pending(isize),
    Applied,
}

impl Find {
    fn try_new(terminal: &Terminal, query: Option<&str>, selection: Selection) -> Result<Self> {
        let mut search = Search::new(terminal)?;
        search.set_needle(terminal, query)?;

        Ok(Self {
            search,
            refresh: false,
            selection,
        })
    }
}

impl Emulator {
    /// Start a new search. Select the newest match after the terminal finishes searching.
    ///
    /// # Errors
    /// Fails if the terminal cannot clear its selection or start the search.
    pub fn find(&mut self, query: &str) -> Result<()> {
        self.clear_selection()?;
        self.start_find(query, Selection::Pending(0))
    }

    /// Search for a copy-mode motion without replacing the selection anchor. Reuse a search for
    /// the same query.
    ///
    /// # Errors
    /// Fails if the terminal cannot read the previous query or start a search.
    pub fn prepare_copy_find(&mut self, query: &str) -> Result<()> {
        if let Some(Find {
            search,
            selection: Selection::Copy,
            ..
        }) = self.find.as_ref()
            && search.needle()? == Some(query)
        {
            return Ok(());
        }

        self.start_find(query, Selection::Copy)
    }

    fn start_find(&mut self, query: &str, selection: Selection) -> Result<()> {
        self.align_scroll();
        self.find = Some(Find::try_new(self.term.get(), Some(query), selection)?);
        Ok(())
    }

    // Ghostty searches belong to one terminal. Keep the query and queued keys across a reset.
    pub(super) fn rebind_find(&self, terminal: &Terminal) -> Result<Option<Find>> {
        let Some(find) = &self.find else {
            return Ok(None);
        };

        let selection = match find.selection {
            Selection::Applied => Selection::Pending(0),
            other => other,
        };

        Ok(Some(Find::try_new(
            terminal,
            find.search.needle()?,
            selection,
        )?))
    }

    /// Return the next match as a viewport column and row. Wrap around and scroll only as far
    /// as necessary. Return `None` if there is no match.
    ///
    /// # Errors
    /// Fails if the terminal cannot read the matches or map them to screen positions.
    pub fn move_to_copy_match(
        &mut self,
        column: u16,
        row: u16,
        direction: FindDirection,
    ) -> Result<Option<(u16, u16)>> {
        let Some(Find { search, .. }) = self.find.as_ref() else {
            return Ok(None);
        };

        let terminal = self.term.get();
        let scrollbar = terminal.scrollbar()?;
        let cursor = (scrollbar.offset + u64::from(row), column);
        let key = |point: PointCoordinate| (u64::from(point.y), point.x);
        let ahead = |candidate, origin| match direction {
            FindDirection::Older => candidate < origin,
            FindDirection::Newer => candidate > origin,
        };

        let matches = search.matches(terminal)?;
        let mut nearest = None;
        let mut wrap = None;

        for selection in matches {
            let Some(point) =
                terminal.point_from_grid_ref(&selection.start(), PointSpace::Screen)?
            else {
                continue;
            };

            let position = key(point);
            let nearer = |current| ahead(key(current), position);
            if ahead(position, cursor) && nearest.is_none_or(nearer) {
                nearest = Some(point);
            }

            if wrap.is_none_or(nearer) {
                wrap = Some(point);
            }
        }

        let Some(point) = nearest.or(wrap) else {
            return Ok(None);
        };

        Ok(Some((
            point.x,
            self.reveal_copy_row(point.y.into(), scrollbar.offset),
        )))
    }

    /// Advance the search. Return the count so far and whether another step is necessary.
    ///
    /// # Errors
    /// Fails if the terminal cannot scan the buffer or select the requested match.
    pub fn find_progress(&mut self) -> Result<FindProgress> {
        let Some(Find {
            search,
            refresh,
            selection,
        }) = self.find.as_mut()
        else {
            return Ok(FindProgress::default());
        };

        let terminal = self.term.get();
        if *refresh || search.status()? == Status::FeedRequired {
            *refresh = false;
            search.feed(terminal)?;
        }

        let pending = search.tick()? != Status::Complete;
        let count = search.total_matches()?;

        if !pending
            && count != 0
            && let Selection::Pending(offset) = selection
        {
            if search.selected_index()?.is_none() {
                search.select_next(terminal)?;
            }

            let direction = if *offset > 0 {
                FindDirection::Older
            } else {
                FindDirection::Newer
            };

            for _ in 0..offset.unsigned_abs() % count {
                direction.step(search, terminal)?;
            }

            terminal.set_selection(search.selected_match(terminal)?.as_ref())?;
            *selection = Selection::Applied;
            self.redraw = true;
        }

        Ok(FindProgress { count, pending })
    }

    /// Move one match toward older or newer output. Queue the step if the first match is
    /// pending.
    ///
    /// # Errors
    /// Fails if the terminal cannot change or read the current match.
    pub fn find_step(&mut self, direction: FindDirection) -> Result<()> {
        self.align_scroll();
        let Some(Find {
            search, selection, ..
        }) = self.find.as_mut()
        else {
            return Ok(());
        };

        match selection {
            Selection::Copy => return Ok(()),
            Selection::Pending(offset) => {
                *offset = match direction {
                    FindDirection::Older => offset.saturating_add(1),
                    FindDirection::Newer => offset.saturating_sub(1),
                };
                return Ok(());
            }
            Selection::Applied => (),
        }

        let terminal = self.term.get();
        direction.step(search, terminal)?;
        terminal.set_selection(search.selected_match(terminal)?.as_ref())?;
        self.redraw = true;

        Ok(())
    }

    /// Stop searching and leave the current selection available for copying.
    pub fn finish_find(&mut self) {
        self.find = None;
    }
}
