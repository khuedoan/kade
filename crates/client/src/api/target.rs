//! Resolve human selectors within a single host revision.

use kade_protocol::api::block::TerminalResource;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::api::window::WindowView;
use kade_protocol::names::{Candidate, LookupError, resolve_id};
use kade_protocol::{BlockId, WindowId};

/// Select a window by one-based position, ID, label or ID suffix.
///
/// # Errors
/// Reject ambiguous selectors and positions outside the supplied scope.
pub fn window<'a>(
    windows: impl IntoIterator<Item = &'a WindowView>,
    reference: &str,
) -> Result<WindowId, LookupError<WindowId>> {
    let mut windows = windows.into_iter();
    if let [b'1'..=b'9', ..] = reference.as_bytes()
        && let Ok(position) = reference.parse::<usize>()
    {
        return windows
            .nth(position - 1)
            .map(|window| window.id)
            .ok_or(LookupError::Unknown("window"));
    }
    resolve_id(
        "window",
        reference,
        windows.map(|window| Candidate {
            id: window.id,
            handle: None,
            label: Some(&window.layout.name),
        }),
    )
}

/// Select a placed or detached block by ID, handle, label or ID suffix.
///
/// # Errors
/// Reject an unknown or ambiguous selector.
pub fn block(catalog: &Catalog, reference: &str) -> Result<BlockId, LookupError<BlockId>> {
    resolve_id(
        "block",
        reference,
        catalog
            .terminals
            .iter()
            .map(TerminalResource::candidate)
            .chain(catalog.services.iter().map(|service| Candidate {
                id: service.block_id,
                handle: None,
                label: None,
            })),
    )
}

/// Find a block's window. Detached blocks have no placement.
#[must_use]
pub fn containing(windows: &[WindowView], block: BlockId) -> Option<&WindowView> {
    windows
        .iter()
        .find(|window| window.layout.blocks.contains(&block))
}
