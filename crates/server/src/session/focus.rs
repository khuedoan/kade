//! Commit shared window selection with its layout, independently of input control.
use crate::session::Sessions;
use crate::{Error, Result};
use kade_protocol::SessionId;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::WindowView;
use kade_session::layout::navigation::{AtEdge, Cycle, Direction};
use kade_session::window::WindowLayout;
use kade_session::{BlockId, SessionScope, WindowFocus, WindowId};
use std::collections::BTreeMap;

pub(super) fn replace_block(focus: &mut WindowFocus, outgoing: BlockId, incoming: BlockId) {
    if focus.focused_block_id == outgoing {
        focus.focused_block_id = incoming;
        focus.zoomed_block_id = None;
    }
}

#[derive(Clone)]
struct Trail<Id> {
    visited: Vec<Id>,
    order: Vec<Id>,
}

impl<Id> Default for Trail<Id> {
    fn default() -> Self {
        Self {
            visited: Vec::new(),
            order: Vec::new(),
        }
    }
}

impl<Id: Copy + Eq> Trail<Id> {
    fn remember(&mut self, selected: Id, order: impl FnOnce(&mut Vec<Id>)) {
        self.order.clear();
        order(&mut self.order);
        self.visited
            .retain(|&id| id != selected && self.order.contains(&id));
        self.visited.push(selected);
    }

    fn candidates(&self) -> impl Iterator<Item = &Id> {
        let index = self
            .order
            .iter()
            .position(|id| Some(id) == self.visited.last())
            .unwrap_or(self.order.len());
        let (before, after) = self.order.split_at(index);
        self.visited
            .iter()
            .rev()
            .chain(after.iter().skip(1))
            .chain(before.iter().rev())
    }
}

#[derive(Clone, Default)]
pub(crate) struct History {
    windows: Trail<WindowId>,
    blocks: BTreeMap<WindowId, Trail<BlockId>>,
}

impl History {
    pub(super) fn adopt(&mut self, id: WindowId, origin: &Self) {
        if let Some(history) = origin.blocks.get(&id) {
            self.blocks.insert(id, history.clone());
        }
    }

    pub(super) fn active<'a>(
        &self,
        entries: impl Iterator<Item = &'a WindowView> + Clone,
    ) -> Option<WindowId> {
        entries
            .clone()
            .find(|entry| entry.focus.is_active)
            .map(|entry| entry.id)
            .or_else(|| {
                self.windows
                    .candidates()
                    .copied()
                    .find(|&id| entries.clone().any(|entry| entry.id == id))
            })
            .or_else(|| entries.map(|entry| entry.id).next())
    }

    pub(super) fn reconcile_window(&self, entry: &mut WindowView, active: Option<WindowId>) {
        let candidates = self
            .blocks
            .get(&entry.id)
            .into_iter()
            .flat_map(Trail::candidates);
        entry.focus = entry
            .focus
            .reconciled(&entry.layout.blocks, &entry.layout.floating, candidates)
            .expect("a window has at least one tiled block");
        entry.focus.is_active = active == Some(entry.id);
    }

    pub(super) fn reconcile(&self, windows: &mut [WindowView]) {
        let active = self.active(windows.iter());
        for entry in windows {
            self.reconcile_window(entry, active);
        }
    }

    pub(super) fn remember(&mut self, windows: &[WindowView]) {
        self.blocks
            .retain(|id, _| windows.iter().any(|w| w.id == *id));
        for entry in windows {
            if entry.focus.is_active {
                self.windows.remember(entry.id, |order| {
                    order.extend(windows.iter().map(|w| w.id));
                });
            }
            // When no visit survives, windows prefer the next tab and panes the previous block.
            self.blocks.entry(entry.id).or_default().remember(
                entry.focus.focused_block_id,
                |order| {
                    entry
                        .layout
                        .tree
                        .visit_panes(|slot| order.push(entry.layout.blocks[usize::from(slot)]));
                    order.reverse();
                },
            );
        }
    }
}

pub(super) fn activate(windows: &mut [WindowView], session: Option<SessionId>, id: WindowId) {
    for entry in windows.iter_mut().filter(|entry| entry.session == session) {
        entry.focus.is_active = entry.id == id;
    }
}

pub(crate) fn select(windows: &mut [WindowView], index: usize, block: BlockId, zoomed: bool) {
    activate(windows, windows[index].session, windows[index].id);
    windows[index].focus = WindowFocus {
        is_active: true,
        focused_block_id: block,
        zoomed_block_id: zoomed.then_some(block),
    };
}

#[derive(Clone, Copy)]
pub(crate) enum FocusStep {
    Pane(Cycle),
    Window(Cycle),
    Direction(Direction),
}

#[derive(Clone, Copy)]
pub(crate) enum Focus {
    Window,
    Block(BlockId),
    Zoom(BlockId),
}

impl Focus {
    fn apply(self, tab: &WindowLayout, focus: &mut WindowFocus) -> Result<()> {
        let (Self::Block(block) | Self::Zoom(block)) = self else {
            focus.is_active = true;
            return Ok(());
        };

        if WindowFocus::new(block).visible(&tab.blocks, &tab.floating) != Some(block) {
            return Err(Error::Missing("visible block in this window"));
        }
        *focus = WindowFocus {
            is_active: true,
            focused_block_id: block,
            zoomed_block_id: matches!(self, Self::Zoom(_)).then_some(block),
        };
        Ok(())
    }
}

impl Sessions {
    pub(crate) fn focus(&self, window: WindowId, target: Focus) -> Result<CatalogVersion> {
        self.edit_window(window, |_, _, tab, focus| target.apply(tab, focus))
    }

    pub(crate) fn focus_relative(
        &self,
        scope: SessionScope,
        step: FocusStep,
        edge: AtEdge,
    ) -> Result<CatalogVersion> {
        let committed = self.transact(|edit, _| {
            let windows = edit
                .state()
                .directory
                .scope_windows(scope)
                .ok_or(Error::Missing("session"))?;
            let current = windows
                .iter()
                .position(|entry| entry.focus.is_active)
                .ok_or(Error::Conflict(match scope {
                    SessionScope::Ungrouped => "No ungrouped windows",
                    SessionScope::Named(_) => "Session has no windows",
                }))?;
            let active = &windows[current];
            let target = match step {
                FocusStep::Window(cycle) => cycle
                    .select(windows, Some(current), edge)
                    .map(|window| (window.id, Focus::Window)),
                FocusStep::Pane(cycle) => active
                    .step_block(cycle, edge)
                    .map(|block| (active.id, Focus::Block(block))),
                FocusStep::Direction(direction) => active
                    .adjacent_block(direction, edge)
                    .map(|block| (active.id, Focus::Block(block))),
            };
            if let Some((window, target)) = target {
                edit.edit_window(window, |_, _, tab, focus| target.apply(tab, focus))?;
            }
            Ok(())
        })?;
        Ok(committed.version)
    }
}

#[test]
fn lean_active_window() {
    use super::windows::window;
    use kade_protocol::api::window::SplitAxis;
    use std::num::NonZeroU128;
    use std::slice::from_ref;
    let traces = include_str!("../../tests/fixtures/active-window.tsv");
    assert_eq!(traces.lines().count(), 160);
    for trace in traces.lines() {
        let [recent, visible, expected, pane]: [&str; 4] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let indices = |s: &str| {
            s.bytes()
                .filter(|b| *b != b'-')
                .map(|b| usize::from(b - b'0'))
                .collect::<Vec<_>>()
        };
        let windows = || {
            (1..=4)
                .map(|n| {
                    let id = NonZeroU128::new(n).unwrap();
                    window(WindowId(id), BlockId(id), None, String::new())
                })
                .collect::<Vec<_>>()
        };
        let mut history = History::default();
        let mut all = windows();
        let mut pane_history = History::default();
        let mut split = all[0].clone();
        for i in 1..4u8 {
            split
                .layout
                .blocks
                .push(all[usize::from(i)].layout.blocks[0]);
            assert!(split.layout.tree.split(i - 1, i, SplitAxis::Horizontal));
        }
        for index in indices(recent).into_iter().rev() {
            let block = all[index].layout.blocks[0];
            select(&mut all, index, block, false);
            history.remember(&all);
            split.focus = WindowFocus::new(block);
            pane_history.remember(from_ref(&split));
        }
        let mut shown: Vec<_> = indices(visible)
            .iter()
            .map(|&index| all[index].clone())
            .collect();
        history.reconcile(&mut shown);
        let selected: Vec<_> = shown
            .iter()
            .filter(|w| w.focus.is_active)
            .map(|w| w.id)
            .collect();
        let choice = indices(expected).first().map(|&index| &all[index]);
        assert_eq!(
            selected.as_slice(),
            choice.map(|w| w.id).as_slice(),
            "{trace}"
        );
        let open: Vec<_> = shown.iter().map(|w| w.layout.blocks[0]).collect();
        let missing = WindowFocus::new(BlockId(NonZeroU128::MAX));
        let candidates = pane_history
            .blocks
            .get(&split.id)
            .into_iter()
            .flat_map(Trail::candidates);
        let focus = missing.reconciled(&open, &[], candidates);
        assert_eq!(
            focus.map(|f| f.focused_block_id),
            indices(pane).first().map(|&i| all[i].layout.blocks[0]),
            "{trace}"
        );
    }
}
