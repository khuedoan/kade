use super::{Change, Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::WindowId;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::{
    FileWindow, MAX_PANES_PER_WINDOW, SplitAxis, SplitRatio, SplitTree, WindowLayout,
    validate_file_windows,
};

impl Sessions {
    pub(crate) fn edit_files(
        &self,
        id: WindowId,
        at: CatalogVersion,
        content: Option<FileWindow>,
    ) -> Result<CatalogVersion> {
        self.transact(|edit, _| {
            let state = edit.state();
            let previous = state.file_windows.iter().find(|files| files.id == id);
            if at.epoch != state.version.epoch
                || previous.map_or(0, |files| files.revision) != at.revision
            {
                return Err(Error::Stale("File layout changed"));
            }
            if previous.is_none() && state.directory.window(id).is_none() {
                return Err(Error::Missing("window"));
            }
            if let Some(files) = &content {
                files.validate()?;
                let session = state
                    .directory
                    .window(id)
                    .map_or_else(|| previous.and_then(|old| old.session), |tab| tab.session);
                if files.id != id || files.session != session {
                    return Err(Error::Invalid("file window owner"));
                }
            }
            let draft = edit.stage(Change::Durable);
            draft.file_windows.retain(|files| files.id != id);
            if let Some(mut files) = content {
                files.revision = draft.version.revision;
                draft.file_windows.push(files);
            }
            validate_file_windows(
                &draft.file_windows,
                &draft.directory.windows().cloned().collect::<Vec<_>>(),
                |id| draft.blocks.scope(*id).is_some(),
            )?;
            Ok(())
        })
        .map(|commit| commit.version)
    }
}

impl Workspace {
    pub(super) fn reconcile_files(&mut self) -> Result<()> {
        self.file_windows.retain(|files| {
            self.directory.window(files.id).is_some()
                || files
                    .session
                    .is_none_or(|id| self.directory.session(id).is_some())
        });
        for files in &mut self.file_windows {
            let tab = self.directory.window(files.id);
            let previous = files.layout.clone();
            files.retain_terminals(|id| tab.is_some_and(|tab| tab.layout.blocks.contains(id)));
            let session = tab.map_or(files.session, |tab| tab.session);
            if let Some(tab) = tab {
                merge_terminals(&mut files.layout, &tab.layout)?;
            }
            if previous != files.layout || files.session != session {
                files.session = session;
                files.revision = self.version.revision;
                files.validate()?;
            }
            if files
                .files
                .keys()
                .any(|id| self.blocks.scope(*id).is_some())
            {
                return Err(Error::Invalid("file block already in use"));
            }
        }
        Ok(())
    }
}

fn merge_terminals(mixed: &mut WindowLayout, shells: &WindowLayout) -> Result<()> {
    mixed.name.clone_from(&shells.name);
    mixed.automatic_name = shells.automatic_name;
    let mut slots = Vec::with_capacity(shells.blocks.len());
    for id in &shells.blocks {
        let index = mixed
            .blocks
            .iter()
            .position(|block| block == id)
            .unwrap_or_else(|| {
                mixed.blocks.push(*id);
                mixed.blocks.len() - 1
            });
        if index >= MAX_PANES_PER_WINDOW {
            return Err(Error::Invalid("too many blocks in window"));
        }
        slots.push(u8::try_from(index).map_err(|_| Error::Invalid("pane index"))?);
    }
    let slot = |index: u8| slots.get(usize::from(index)).copied();
    let mut tree = shells
        .tree
        .filter_map_panes(slot)
        .ok_or(Error::Invalid("empty window"))?;
    let previous = mixed
        .tree
        .filter_map_panes(|i| slots.contains(&i).then_some(i));
    if previous.as_ref() != Some(&tree) {
        if previous.is_some() {
            tree.merge_splits(&mixed.tree, &slots);
        } else {
            tree = SplitTree::join(
                SplitAxis::Horizontal,
                SplitRatio::HALF,
                false,
                mixed.tree.clone(),
                tree,
            );
        }
        mixed.tree = tree;
    }
    let projected: Vec<_> = mixed
        .floating
        .iter()
        .filter_map(|group| group.filter_map(|i| slots.contains(&i).then_some(i)))
        .collect();
    let current: Vec<_> = shells
        .floating
        .iter()
        .filter_map(|group| group.filter_map(slot))
        .collect();
    if current != projected {
        mixed.floating = current;
    }
    Ok(())
}
