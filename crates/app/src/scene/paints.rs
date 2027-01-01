//! Count real paints separately from GPUI replays in one in-memory workspace.

use super::Workspace;
use crate::workspace::{View, WorkspaceView};
use gpui::App;
use kade_client::PaneId;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::mem;
use std::rc::Rc;

/// Completed paint calls since this scene was last sampled.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct SurfacePaints {
    /// Terminal bodies, indexed by pane identity.
    pub panes: BTreeMap<PaneId, u64>,
    /// Scrollable tab lists, excluding toolbar, search editor and footer.
    pub tab_lists: u64,
}

#[derive(Clone, Default)]
pub(crate) struct Paints(Rc<RefCell<Draw>>);

#[derive(Default)]
struct Draw {
    counts: SurfacePaints,
    #[cfg(feature = "visual-tests")]
    reference: bool,
}

impl PartialEq for Paints {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Paints {
    #[cfg(feature = "visual-tests")]
    pub(crate) fn with_rows<T>(
        paints: Option<&Self>,
        window: &mut gpui::Window,
        capture: impl FnOnce(&mut gpui::Window) -> T,
    ) -> T {
        match paints {
            Some(probe) => window.with_id(("reference-rows", Rc::as_ptr(&probe.0).addr()), capture),
            None => capture(window),
        }
    }

    #[cfg(feature = "visual-tests")]
    pub(crate) fn is_reference(&self) -> bool {
        self.0.borrow().reference
    }

    pub(crate) fn pane(&self, id: PaneId) {
        *self.0.borrow_mut().counts.panes.entry(id).or_default() += 1;
    }

    pub(crate) fn tab_list(&self) {
        self.0.borrow_mut().counts.tab_lists += 1;
    }
}

impl WorkspaceView {
    pub(crate) fn surface_paints(&self) -> Option<Paints> {
        let View::Scene(services) = self.view() else {
            return None;
        };

        Some(services.paints.clone())
    }
}

impl Workspace {
    /// Read and reset paint counts for the active desktop.
    #[must_use]
    pub fn take_surface_paints(&self, cx: &App) -> SurfacePaints {
        self.active(cx)
            .read(cx)
            .workspace
            .surface_paints()
            .map_or_default(|paints| mem::take(&mut *paints.0.borrow_mut()).counts)
    }

    /// Prepare a fresh reference frame on the next draw. The new counter
    /// deliberately breaks equality with every previously cached snapshot.
    pub fn discard_surface_cache(&self, cx: &mut App) {
        self.active(cx).update(cx, |app, _| {
            let paints = Paints::default();
            #[cfg(feature = "visual-tests")]
            {
                paints.0.borrow_mut().reference = true;
            }
            app.workspace.replace_scene_paints(paints);
        });
    }
}
