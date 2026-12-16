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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GridSize, tests};
    use anyhow::Result;
    use kade_protocol::terminal::Event;

    const SHORT_GRID: GridSize = GridSize {
        columns: 32,
        rows: 2,
    };

    fn match_count(view: &mut Emulator) -> Result<usize> {
        for _ in 0..32 {
            let progress = view.find_progress()?;
            if !progress.pending {
                return Ok(progress.count);
            }
        }

        anyhow::bail!("Search did not finish")
    }

    #[test]
    fn active_search_follows_a_replaced_screen() -> Result<()> {
        let mut host = crate::new_terminal(SHORT_GRID)?;
        host.vt_write(b"mesh-replay-");

        let mut view = Emulator::try_new()?;
        view.find("mesh-replay-")?;
        assert_eq!(match_count(&mut view)?, 0);

        tests::restore(&mut view, &host)?;
        assert_eq!(match_count(&mut view)?, 1);
        assert_eq!(view.copy_selection()?.as_deref(), Some("mesh-replay-"));

        view.apply(Event::Reset)?;
        view.apply(Event::Replay(b"next mesh-replay-".to_vec()))?;
        assert_eq!(match_count(&mut view)?, 1);
        assert_eq!(view.copy_selection()?.as_deref(), Some("mesh-replay-"));

        view.finish_find();
        tests::restore(&mut view, &host)?;
        assert_eq!(view.find_progress()?, FindProgress::default());
        assert_eq!(view.copy_selection()?, None);

        Ok(())
    }

    #[test]
    fn a_replaced_copy_search_leaves_selection_to_the_user() -> Result<()> {
        let mut host = crate::new_terminal(SHORT_GRID)?;
        host.vt_write(b"next harbor");

        let mut view = Emulator::try_new()?;
        view.prepare_copy_find("harbor")?;
        tests::restore(&mut view, &host)?;
        assert_eq!(match_count(&mut view)?, 1);

        view.find_step(FindDirection::Newer)?;
        assert_eq!(view.copy_selection()?, None);
        assert_eq!(
            view.move_to_copy_match(0, 0, FindDirection::Newer)?,
            Some((5, 0))
        );

        Ok(())
    }

    fn direction(key: u8) -> FindDirection {
        match key {
            b'o' => FindDirection::Older,
            b'n' => FindDirection::Newer,
            _ => panic!("unknown Find step {key}"),
        }
    }

    #[test]
    fn lean_find_steps() -> Result<()> {
        for line in include_str!("../tests/fixtures/find.tsv").lines() {
            let [count, keys, expected]: [&str; 3] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let count = count.parse::<usize>()?;
            let row = u32::try_from(count - 1 - expected.parse::<usize>()?)?;

            let data = vec!["harbor"; count].join("\r\n");
            let mut host = crate::new_terminal(SHORT_GRID)?;
            host.vt_write(data.as_bytes());

            for split in 0..=keys.len() {
                for replace in [false, true] {
                    let mut terminal = Emulator::try_new()?;
                    terminal.resize(SHORT_GRID)?;
                    if !replace {
                        terminal.feed(data.as_bytes());
                    }

                    terminal.find("harbor")?;
                    let (early, late) = keys.split_at(split);
                    for key in early.bytes() {
                        terminal.find_step(direction(key))?;
                    }

                    if replace {
                        assert_eq!(match_count(&mut terminal)?, 0);
                        terminal.apply(Event::Reset)?;
                        tests::restore(&mut terminal, &host)?;
                    }

                    assert_eq!(match_count(&mut terminal)?, count);

                    for key in late.bytes() {
                        terminal.find_step(direction(key))?;
                    }

                    assert_eq!(terminal.copy_selection()?.as_deref(), Some("harbor"));
                    let grid = terminal.term.get();
                    let selection = grid.selection()?.unwrap();
                    let point = grid
                        .point_from_grid_ref(&selection.start(), PointSpace::Screen)?
                        .unwrap();
                    assert_eq!(point.y, row, "{line} split at {split}, replace={replace}");
                }
            }
        }

        Ok(())
    }

    #[test]
    fn replacing_the_query_discards_queued_steps() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(SHORT_GRID)?;
        terminal.feed(b"harbor A\r\n1\r\n2\r\nharbor B");
        let start = terminal.scroll_position()?;

        terminal.find("har")?;
        terminal.find_step(FindDirection::Older)?;
        terminal.find("harbor")?;

        assert_eq!(match_count(&mut terminal)?, 2);
        assert_eq!(terminal.copy_selection()?.as_deref(), Some("harbor"));
        assert_eq!(terminal.scroll_position()?, start);

        Ok(())
    }

    #[test]
    fn copy_search_moves_relative_to_the_cursor_and_keeps_the_selection_anchor() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 20,
            rows: 4,
        })?;
        terminal.feed(b"hit one\r\nstart hit two\r\nhit three\r\nlast\r\n");
        terminal.scroll_to_edge(crate::ScrollbackEdge::Top);

        terminal.start_selection(0, 1, false)?;
        terminal.prepare_copy_find("hit")?;
        assert_eq!(match_count(&mut terminal)?, 3);

        let older = terminal.move_to_copy_match(0, 1, FindDirection::Older)?;
        assert_eq!(older, Some((0, 0)));
        let newer = terminal.move_to_copy_match(0, 1, FindDirection::Newer)?;
        assert_eq!(newer, Some((6, 1)));
        let latest = terminal.move_to_copy_match(6, 1, FindDirection::Newer)?;
        assert_eq!(latest, Some((0, 2)));

        terminal.extend_selection(6, 1)?;
        assert_eq!(terminal.copy_selection()?.as_deref(), Some("start h"));
        assert_eq!(
            terminal.move_to_copy_match(0, 2, FindDirection::Newer)?,
            Some((0, 0))
        );

        Ok(())
    }

    #[test]
    fn find_cycles_through_matches_outside_the_viewport() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.resize(GridSize {
            columns: 40,
            rows: 4,
        })?;
        emulator.feed(
            b"first match\r\nsecond line\r\nthird line\r\nfourth line\r\nfifth line\r\nlast match",
        );

        emulator.find("match")?;
        assert_eq!(match_count(&mut emulator)?, 2);
        assert_eq!(emulator.copy_selection()?.as_deref(), Some("match"));

        let start = emulator.scroll_position()?.0;
        emulator.find_step(FindDirection::Older)?;
        assert_ne!(emulator.scroll_position()?.0, start);

        emulator.find_step(FindDirection::Newer)?;
        assert_eq!(emulator.scroll_position()?.0, start);

        Ok(())
    }
}
