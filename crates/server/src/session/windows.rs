use crate::session::window_registry::WindowDraft;
use crate::session::{Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::api::block::PaneSplit;
use kade_protocol::api::window::{
    MAX_PANES_PER_WINDOW, SplitAnchor, SplitPlacement, SplitTree, TiledLayout, WindowLayout,
    WindowView,
};
use kade_protocol::names::valid_tab_name;
use kade_protocol::{ProcessRef, SessionId};
use kade_session::{BlockId, WindowId};
use std::collections::BTreeSet;

impl Workspace {
    pub(super) fn new_window(
        &self,
        id: WindowId,
        pane: BlockId,
        session: Option<SessionId>,
    ) -> WindowView {
        let name = self.next_tab_name(session);
        window(id, pane, session, name)
    }
}

pub(crate) fn window(
    id: WindowId,
    pane: BlockId,
    session: Option<SessionId>,
    name: String,
) -> WindowView {
    WindowView {
        id,
        focus: kade_session::WindowFocus::new(pane),
        layout: WindowLayout {
            name,
            automatic_name: true,
            blocks: vec![pane],
            tree: TiledLayout::Pane { pane: 0 },
            floating: Vec::new(),
        },
        session,
    }
}

impl Sessions {
    pub(crate) fn rename_tab(&self, id: WindowId, name: Option<String>) -> Result<()> {
        if name.as_deref().is_some_and(|name| !valid_tab_name(name)) {
            return Err(Error::Invalid("tab name"));
        }

        self.edit_window(id, |state, scope, tab, _| {
            let automatic = name.is_none();
            if automatic && tab.automatic_name {
                return Ok(());
            }
            let name = name.unwrap_or_else(|| state.next_tab_name(scope.id()));
            tab.name = name;
            tab.automatic_name = automatic;
            Ok(())
        })
        .map(drop)
    }

    pub(super) fn edit_windows<T>(
        &self,
        edit: impl FnOnce(&mut WindowDraft<'_>) -> Result<T>,
    ) -> Result<T> {
        self.transact(|change, writer| {
            let state = change.state();
            let mut draft = WindowDraft {
                state,
                writer,
                entries: state.directory.to_vec(),
            };
            let value = edit(&mut draft)?;

            change.replace_windows(draft.entries);
            Ok(value)
        })
        .map(|committed| committed.value)
    }

    pub(crate) fn adopt_window(
        &self,
        id: WindowId,
        tab: WindowLayout<ProcessRef>,
        before: Option<WindowId>,
    ) -> Result<WindowView> {
        self.edit_windows(|windows| {
            let tab = windows.state.resolve_tab(tab)?;
            let members: BTreeSet<_> = tab.blocks.iter().collect();
            if let Some(owner) = windows.entries.iter().find(|entry| {
                entry
                    .layout
                    .blocks
                    .iter()
                    .any(|pane| members.contains(pane))
            }) {
                if owner.layout.blocks.iter().collect::<BTreeSet<_>>() != members {
                    return Err(Error::Stale(
                        "Panes moved to another host tab. Open that tab and try again.",
                    ));
                }
                return Ok(windows.reply(owner));
            }

            let scope = windows.state.block(tab.blocks[0])?.scope;
            windows.check_new_window(id, scope)?;
            if !tab
                .blocks
                .iter()
                .all(|block| windows.state.blocks.scope(*block) == Some(scope))
            {
                return Err(Error::Conflict("Panes belong to different sessions"));
            }
            let entry = WindowView {
                id,
                focus: kade_session::WindowFocus::new(tab.blocks[0])
                    .reconciled(&tab.blocks, &tab.floating, &[])
                    .ok_or(Error::Invalid("window layout"))?,
                layout: tab,
                session: scope.id(),
            };

            let index = windows
                .insertion_index(before)?
                .unwrap_or(windows.entries.len());
            windows.entries.insert(index, entry.clone());

            Ok(windows.reply(&entry))
        })
    }
}

pub(super) struct SplitWindow {
    pub(super) window: WindowView,
    pub(super) guard: SplitGuard,
}

pub(super) struct SplitGuard {
    session: Option<SessionId>,
    group: Option<Box<SplitTree<BlockId>>>,
    layer: Option<BlockId>,
}

impl SplitGuard {
    pub(super) fn check(&self, current: &Self) -> Result<()> {
        if self.session != current.session {
            return Err(Error::Stale("Split target changed session"));
        }
        if self.layer != current.layer {
            return Err(Error::Stale("Split target changed layer"));
        }
        if self.group != current.group {
            return Err(Error::Stale("Split group changed during launch"));
        }
        Ok(())
    }
}

impl Workspace {
    pub(super) fn split_window(
        &self,
        split: &PaneSplit,
        tree: &TiledLayout,
        blocks: &[BlockId],
    ) -> Result<SplitWindow> {
        let PaneSplit {
            id,
            anchor: after,
            direction,
            percent,
            bounds,
            ..
        } = *split;
        let shell = self.visible_terminal(after.primary())?;
        if let SplitAnchor::Group { second, .. } = after {
            self.visible_terminal(second)?;
        }
        let mut hosted = self
            .directory
            .window(id)
            .ok_or(Error::Missing("window"))?
            .clone();
        let tab = &mut hosted.layout;
        let anchor = after
            .try_map(|process| {
                let index = tab
                    .blocks
                    .iter()
                    .position(|&block| block == process.block)?;
                u8::try_from(index).ok()
            })
            .ok_or(Error::Stale("Split anchor is no longer in this tab"))?;
        if !anchor.in_one_layer(&tab.floating) {
            return Err(Error::Conflict("Choose two different panes in one layer"));
        }
        let layer = tab
            .floating
            .iter()
            .find(|group| group.contains(anchor.primary()))
            .map(|group| tab.blocks[usize::from(group.pane)]);
        let group = match anchor {
            SplitAnchor::Pane(_) => None,
            SplitAnchor::Group { .. } => {
                let branch = anchor
                    .branch(&tab.tree)
                    .ok_or(Error::Stale("Split group no longer exists"))?;
                branch
                    .filter_map_panes(|slot| tab.blocks.get(usize::from(slot)).copied())
                    .map(Box::new)
            }
        };

        let placement = direction
            .placement()
            .unwrap_or_else(|| SplitPlacement::After(shell.value.best_fit_axis()));

        if tab.blocks.len() + blocks.len() > MAX_PANES_PER_WINDOW {
            return Err(Error::LayoutLimit);
        }
        let start = u8::try_from(tab.blocks.len())?;
        let added = tree
            .filter_map_panes(|slot| start.checked_add(slot))
            .ok_or(Error::LayoutLimit)?;
        let layout = &mut tab.tree;
        if !layout.insert_subtree(
            anchor,
            &added,
            placement,
            percent.map(|share| share.first_child(placement)),
            self.settings.split_policy,
        ) {
            return Err(Error::Stale("Split anchor is no longer in the layout"));
        }

        tab.blocks.extend_from_slice(blocks);
        if !layout.valid_for(tab.blocks.len()) {
            return Err(Error::LayoutLimit);
        }

        layout.place_split(&mut tab.floating, anchor.primary(), start, bounds)?;
        let after = if bounds.is_some() {
            start
        } else {
            anchor.primary()
        };
        for slot in (start + 1)..u8::try_from(tab.blocks.len())? {
            layout.place_split(&mut tab.floating, after, slot, None)?;
        }

        Ok(SplitWindow {
            guard: SplitGuard {
                session: hosted.session,
                group,
                layer,
            },
            window: hosted,
        })
    }
}
