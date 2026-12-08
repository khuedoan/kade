//! Resolve a group of tabs in catalog order. Validate the entire move before changing the list.

use super::{WindowId, WindowView};
use std::collections::BTreeSet;
use std::ops::Range;

/// One terminal is required for every hosted tab, including tabs held for Undo.
pub const MAX_HOSTED_WINDOWS: usize = crate::MAX_HOSTED_TERMINALS;

vstd::prelude::verus! {

/// A live tab takes precedence over a pane it can still restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowIdUse {
    /// No tab or pending Undo holds the ID.
    Available,
    /// A live tab owns the ID.
    Live,
    /// Only an Undo request can restore this tab.
    ReservedForUndo,
}

impl WindowIdUse {
    /// Classify one ID against the same snapshot of live tabs and retained resources.
    #[must_use]
    pub const fn resolve(live: bool, closed_tab: bool, closed_pane: bool) -> (usage: Self)
        ensures
            (usage is Available) == !(live || closed_tab || closed_pane),
            (usage is Live) == live,
            (usage is ReservedForUndo) == (!live && (closed_tab || closed_pane)),
    {
        if live {
            Self::Live
        } else if closed_tab || closed_pane {
            Self::ReservedForUndo
        } else {
            Self::Available
        }
    }
}

}

/// The selection or destination cannot be resolved against the current catalog.
#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum WindowError {
    /// Selection is empty, too large, out of order or out of range.
    #[error("Invalid tab selection")]
    InvalidSelection,
    /// An ID occurs more than once in the request.
    #[error("Duplicate tab in selection")]
    Duplicate,
    /// A selected tab no longer exists.
    #[error("Unknown tab")]
    UnknownTab,
    /// The insertion point is missing or outside the selected sessions.
    #[error("Unknown destination tab")]
    UnknownDestination,
    /// The insertion point moves with the selection.
    #[error("Cannot move a tab before itself")]
    SelectedDestination,
}

/// Find the gap before a window in one of the selected sessions.
/// Ungrouped windows share one scope. Reordering never changes session membership.
///
/// # Errors
/// Return [`WindowError::UnknownDestination`] if the selection has no such anchor.
pub fn move_anchor(
    windows: &[WindowView],
    selection: &[WindowId],
    before: WindowId,
) -> Result<usize, WindowError> {
    let index = windows
        .iter()
        .position(|window| window.id == before)
        .ok_or(WindowError::UnknownDestination)?;
    let scope = windows[index].session;
    if windows
        .iter()
        .any(|window| window.session == scope && selection.contains(&window.id))
    {
        Ok(index)
    } else {
        Err(WindowError::UnknownDestination)
    }
}

/// Resolve unique IDs in catalog order, independently of click order.
///
/// # Errors
/// Reject an empty, oversized, duplicate or stale selection.
pub fn selection_indices<'a, Id: 'a + Ord>(
    catalog: impl IntoIterator<Item = &'a Id>,
    ids: &[Id],
) -> Result<Vec<usize>, WindowError> {
    if !(1..=MAX_HOSTED_WINDOWS).contains(&ids.len()) {
        return Err(WindowError::InvalidSelection);
    }
    let selected: BTreeSet<_> = ids.iter().collect();
    if selected.len() != ids.len() {
        return Err(WindowError::Duplicate);
    }
    let indices: Vec<_> = catalog
        .into_iter()
        .enumerate()
        .filter_map(|(index, id)| selected.contains(id).then_some(index))
        .collect();
    if indices.len() != ids.len() {
        return Err(WindowError::UnknownTab);
    }
    Ok(indices)
}

/// Include the selected tabs, every tab they cross, and the destination anchor.
/// A client must register these tabs together for the host to reproduce its order.
///
/// # Errors
/// Reject an empty selection, unordered or duplicate indices, an index outside the list, or an
/// anchor in the selection.
pub fn window_move_range(
    count: usize,
    selected: &[usize],
    before: Option<usize>,
) -> Result<Range<usize>, WindowError> {
    let Some((&first, &last)) = selected.first().zip(selected.last()) else {
        return Err(WindowError::InvalidSelection);
    };
    if last >= count || !selected.is_sorted_by(|a, b| a < b) {
        return Err(WindowError::InvalidSelection);
    }
    if let Some(index) = before {
        if index >= count {
            return Err(WindowError::UnknownDestination);
        }
        if selected.contains(&index) {
            return Err(WindowError::SelectedDestination);
        }
    }

    Ok(before.map_or(first..count, |anchor| {
        first.min(anchor)..last.max(anchor) + 1
    }))
}

/// Move an ordered selection and return its new range.
///
/// The destination is the item immediately after the gap, or the end.
///
/// # Errors
/// Return the [`window_move_range`] validation error without changing the list.
pub fn move_windows<T>(
    tabs: &mut Vec<T>,
    selected: &[usize],
    before: Option<usize>,
) -> Result<Range<usize>, WindowError> {
    window_move_range(tabs.len(), selected, before)?;
    let gap = before.unwrap_or(tabs.len());
    let start = gap - selected.partition_point(|&index| index < gap);

    let removed: Vec<_> = selected
        .iter()
        .rev()
        .map(|&index| tabs.remove(index))
        .collect();
    tabs.splice(start..start, removed.into_iter().rev());
    Ok(start..start + selected.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_selection_or_destination_cannot_partially_move_tabs() {
        let mut tabs = vec!['a', 'b', 'c', 'd', 'e'];
        let indices = selection_indices(&tabs, &['c', 'a']).unwrap();
        assert_eq!(indices, [0, 2]);
        assert_eq!(
            selection_indices(&tabs, &['a', 'a']),
            Err(WindowError::Duplicate)
        );
        assert_eq!(
            selection_indices(&tabs, &['a', 'f']),
            Err(WindowError::UnknownTab)
        );
        for (selection, before, cause) in [
            (&[][..], None, WindowError::InvalidSelection),
            (&[1, 1], None, WindowError::InvalidSelection),
            (&[3, 1], Some(4), WindowError::InvalidSelection),
            (&[0, 5], None, WindowError::InvalidSelection),
            (&indices, Some(5), WindowError::UnknownDestination),
            (&indices, Some(2), WindowError::SelectedDestination),
        ] {
            assert_eq!(move_windows(&mut tabs, selection, before), Err(cause));
            assert_eq!(tabs, ['a', 'b', 'c', 'd', 'e']);
        }
        assert_eq!(move_windows(&mut tabs, &indices, Some(4)), Ok(2..4));
        assert_eq!(tabs, ['b', 'd', 'a', 'c', 'e']);
    }
}
