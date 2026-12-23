//! Count completed preview paints by tab, independent of the number of terminal panes.

use crate::scene::Workspace;
use gpui::App;
use kade_protocol::WindowId;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::mem;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct Paints(Rc<RefCell<Draw>>);

#[derive(Default)]
struct Draw {
    counts: BTreeMap<WindowId, u64>,
    #[cfg(feature = "visual-tests")]
    reference: bool,
}

impl Paints {
    pub(super) fn for_tab(&self, tab: WindowId) -> Counter {
        Counter {
            paints: self.clone(),
            tab,
        }
    }
}

pub(super) struct Counter {
    paints: Paints,
    tab: WindowId,
}

impl Counter {
    pub(super) fn record(&self) {
        *self
            .paints
            .0
            .borrow_mut()
            .counts
            .entry(self.tab)
            .or_default() += 1;
    }

    #[cfg(feature = "visual-tests")]
    pub(super) fn is_reference(&self) -> bool {
        self.paints.0.borrow().reference
    }
}

impl PartialEq for Counter {
    fn eq(&self, other: &Self) -> bool {
        self.tab == other.tab && Rc::ptr_eq(&self.paints.0, &other.paints.0)
    }
}

impl Workspace {
    /// Request a new snapshot on the next draw, independent of cached frame identity.
    /// Compare those pixels against the normal incremental draw to catch stale previews.
    pub fn discard_tab_previews(&self, cx: &mut App) {
        #[cfg(feature = "visual-tests")]
        self.discard_surface_cache(cx);

        self.active(cx).update(cx, |app, _| {
            if let Some(view) = &mut app.overlay.tab_overview {
                view.paints = Paints::default();
                #[cfg(feature = "visual-tests")]
                {
                    view.paints.0.borrow_mut().reference = true;
                }
            }
        });
    }

    /// Read and reset actual terminal preview paints in the current overview.
    /// Replaying previously drawn GPUI commands does not add a paint.
    #[must_use]
    pub fn take_tab_preview_paints(&self, cx: &App) -> BTreeMap<WindowId, u64> {
        let desktop = self.active(cx);
        let Some(view) = &desktop.read(cx).overlay.tab_overview else {
            return BTreeMap::new();
        };

        mem::take(&mut *view.paints.0.borrow_mut()).counts
    }
}
