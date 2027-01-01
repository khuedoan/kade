//! Window identity, active blocks and layout changes.

use super::catalog::CatalogVersion;
use super::session::{InitialWindowReceipt, SessionScope};
use crate::filesystem::host_path;
use crate::{BlockId, ProcessRef, SessionId, WindowId, frame};

use kade_session::layout;
pub use kade_session::window::{WindowLayout, WindowView};
pub use kade_session::{MAX_HOSTED_TERMINALS, WindowFocus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use kade_session::layout::{
    FloatingBounds, FloatingPane, LayoutError, MAX_FLOATING_PANES, MAX_PANES_PER_WINDOW, PaneMove,
    PanePercent, PanePlacement, SplitAnchor, SplitAxis, SplitDirection, SplitPlacement,
    SplitPolicy, SplitRatio, SplitTree, TiledLayout, floating, geometry,
};
pub use kade_session::window::selection::{
    MAX_HOSTED_WINDOWS, WindowError, move_anchor, move_windows, window_move_range,
};

/// A requested change to the floating groups of a host tab.
pub type FloatingEdit<T = ProcessRef> = layout::FloatingEdit<T>;
/// A requested change to the proportions of a host tab.
pub type SplitResize = layout::SplitResize<ProcessRef>;
/// A change to the existing geometry of a host tab.
pub type LayoutEdit = layout::LayoutEdit<ProcessRef>;

/// The window and newly started terminals from one committed layout build.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowBuildReceipt {
    /// Owner of the window at commit.
    pub session: SessionScope,
    /// Catalog version that first contains the new panes.
    pub version: CatalogVersion,
    /// Destination window and the new terminals in layout order.
    pub window: InitialWindowReceipt,
}

/// What must still match when the host accepts a new tab close.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowCloseGuard {
    /// Close the selected IDs even if another catalog change arrived first.
    #[default]
    Selection,
    /// Close only in the revision the user reviewed.
    Catalog,
    /// Check the owner and processes of each selected tab, ignoring unrelated edits.
    Contents(BTreeMap<WindowId, WindowContents>),
}

/// The resources visible when a user reviewed a tab for closing.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowContents {
    /// The tab's session, or none for an ungrouped tab.
    pub session: Option<SessionId>,
    /// Every process in layout order.
    pub terminals: Vec<ProcessRef>,
}

impl WindowContents {
    /// Capture the owner and every live process, or return none for an incomplete tab.
    pub fn capture(
        window: &WindowView,
        mut process: impl FnMut(BlockId) -> Option<ProcessRef>,
    ) -> Option<Self> {
        let terminals = window
            .layout
            .blocks
            .iter()
            .map(|&block| process(block).filter(|address| address.block == block))
            .collect::<Option<_>>()?;
        Some(Self {
            session: window.session,
            terminals,
        })
    }

    /// Check the owner, pane order and process identities against one live catalog.
    pub fn matches(
        &self,
        window: &WindowView,
        mut current: impl FnMut(ProcessRef) -> bool,
    ) -> bool {
        window.session == self.session
            && window.layout.blocks.len() == self.terminals.len()
            && window
                .layout
                .blocks
                .iter()
                .zip(&self.terminals)
                .all(|(block, process)| *block == process.block && current(*process))
    }
}

/// Which child of the split holds the moved terminal.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitSide {
    /// Left or above the anchor.
    Before,
    /// Right of or below the anchor.
    #[default]
    After,
}

/// Selection after moving a pane between tabs.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveFocus {
    /// Follow the pane if it had focus in its source tab.
    #[default]
    Follow,
    /// Keep the existing destination selection.
    Keep,
}

/// The location a live pane must still occupy when the host admits a move.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum MoveSource {
    /// Not in a tab. Pass null on the wire.
    Detached,
    /// A pane in this exact window.
    Window(WindowId),
}

/// Split an existing pane in the same tab or another tab in the session.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema), schemars(transform = move_anchor_names))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MoveSplit {
    /// Destination window.
    pub id: WindowId,
    /// Pane or branch to split. The default is the first other pane in the tab.
    #[serde(alias = "after", skip_serializing_if = "Option::is_none")]
    pub anchor: Option<SplitAnchor<ProcessRef>>,
    /// Divide the anchor into columns or rows.
    pub axis: SplitAxis,
    /// Place the moving pane after the anchor by default.
    #[serde(default)]
    pub side: SplitSide,
    /// First child's share. Omit to use the host's split policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<SplitRatio>,
}

#[cfg(feature = "schema")]
fn move_anchor_names(schema: &mut schemars::Schema) {
    if let Some(fields) = schema.get_mut("properties") {
        fields["after"] = fields["anchor"].clone();
        schema.insert(
            "not".into(),
            serde_json::json!({"required":["after", "anchor"]}),
        );
    }
}

impl MoveSplit {
    /// Resolve the new pane's position in the layout.
    #[must_use]
    pub const fn placement(self) -> SplitPlacement {
        match self.side {
            SplitSide::Before => SplitPlacement::Before(self.axis),
            SplitSide::After => SplitPlacement::After(self.axis),
        }
    }

    /// Resolve both slots without changing the tab's block order.
    #[must_use]
    pub fn plan(self, tab: &WindowLayout, moving: BlockId) -> Option<PaneMove<u8>> {
        let anchor = if let Some(target) = self.anchor {
            target.try_map(|process| {
                let index = tab
                    .blocks
                    .iter()
                    .position(|&block| block != moving && block == process.block)?;
                u8::try_from(index).ok()
            })?
        } else {
            let index = tab.blocks.iter().position(|&block| block != moving)?;
            SplitAnchor::Pane(index.try_into().ok()?)
        };
        let pane = tab
            .blocks
            .iter()
            .position(|&block| block == moving)
            .unwrap_or(tab.blocks.len());
        Some(PaneMove {
            pane: pane.try_into().ok()?,
            anchor,
            placement: self.placement(),
            ratio: self.ratio,
        })
    }
}

/// Where to place a running terminal.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MoveDestination {
    /// Give the terminal its own window in the same session.
    NewWindow {
        /// Reuse this ID if the request needs a retry.
        id: WindowId,
    },
    /// Split an existing window.
    Split(MoveSplit),
}

impl MoveDestination {
    /// The tab that must appear in the placement receipt.
    #[must_use]
    pub const fn id(&self) -> WindowId {
        match self {
            Self::NewWindow { id } => *id,
            Self::Split(split) => split.id,
        }
    }

    /// Processes to check against the live catalog before a move.
    pub fn anchors(&self) -> impl Iterator<Item = ProcessRef> {
        let target = match self {
            Self::NewWindow { .. } => None,
            Self::Split(split) => split.anchor,
        };
        target.into_iter().flat_map(SplitAnchor::members)
    }

    /// Check ownership and geometry after resolving the process identities.
    #[must_use]
    pub fn matches(&self, window: &WindowView, pane: BlockId) -> bool {
        let layout = &window.layout;
        if self.id() != window.id || !layout.blocks.contains(&pane) {
            return false;
        }
        match self {
            Self::NewWindow { .. } => true,
            Self::Split(split) => split
                .plan(layout, pane)
                .is_some_and(|plan| plan.matches(&layout.tree, &layout.floating)),
        }
    }
}

/// The full layout of a tab that contains files. The terminal projection remains
/// available to process commands. File IDs never identify a process.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileWindow {
    /// Stable tab identity, even after the last shell exits.
    pub id: WindowId,
    /// Session of the tab.
    pub session: Option<SessionId>,
    /// Host revision of the last file edit.
    #[serde(default)]
    pub revision: u64,
    /// File block IDs and absolute paths on this host.
    pub files: BTreeMap<BlockId, String>,
    /// Split tree, floating groups and all visible block IDs.
    pub layout: WindowLayout,
    /// Selected file, or none for terminal focus.
    pub focused: Option<BlockId>,
}

impl FileWindow {
    /// Check file references, paths and split membership.
    ///
    /// # Errors
    /// Reject missing, duplicated or invalid blocks.
    pub fn validate(&self) -> Result<(), super::validation::CatalogError> {
        use super::validation::CatalogError;
        self.layout.validate()?;
        if self.files.is_empty()
            || self
                .files
                .iter()
                .any(|(id, path)| !self.layout.blocks.contains(id) || host_path(path).is_err())
            || self.focused.is_some_and(|id| !self.files.contains_key(&id))
        {
            return Err(CatalogError::Invalid("file block"));
        }
        Ok(())
    }
}

impl FileWindow {
    /// Discard dead terminal references without changing file ownership.
    pub fn retain_terminals(&mut self, keep: impl Fn(&BlockId) -> bool) {
        if self
            .layout
            .blocks
            .iter()
            .any(|id| !self.files.contains_key(id) && !keep(id))
            && let Some(layout) = self
                .layout
                .visible(|id| self.files.contains_key(id) || keep(id))
        {
            self.layout = layout;
        }
    }
}

/// Check all mixed tabs against the terminal projection and the remaining block registry.
///
/// # Errors
/// Reject unknown references, duplicate ownership and excessive resource counts.
pub fn validate_file_windows(
    files: &[FileWindow],
    windows: &[WindowView],
    occupied: impl Fn(&BlockId) -> bool,
) -> Result<(), super::validation::CatalogError> {
    use super::validation::CatalogError;
    use std::collections::HashSet;
    let mut ids = HashSet::new();
    let mut tabs = HashSet::new();
    let mut count = windows.len();
    let mut path_bytes = 0;
    for view in files {
        view.validate()?;
        let tab = windows.iter().find(|tab| tab.id == view.id);
        count += usize::from(tab.is_none());
        path_bytes += view.files.values().map(String::len).sum::<usize>();
        if path_bytes > frame::MAX_MESSAGE_BYTES / 8
            || count > MAX_HOSTED_WINDOWS
            || ids.len() + view.files.len() > MAX_HOSTED_TERMINALS
        {
            return Err(CatalogError::Limit);
        }
        if !tabs.insert(view.id) || view.files.keys().any(|id| occupied(id) || !ids.insert(*id)) {
            return Err(CatalogError::Duplicate("file window or block"));
        }
        if tab.is_some_and(|tab| {
            tab.session != view.session
                || tab
                    .layout
                    .blocks
                    .iter()
                    .any(|id| !view.layout.blocks.contains(id))
        }) || view.layout.blocks.iter().any(|id| {
            !view.files.contains_key(id) && !tab.is_some_and(|tab| tab.layout.blocks.contains(id))
        }) {
            return Err(CatalogError::WrongOwner);
        }
    }
    Ok(())
}
