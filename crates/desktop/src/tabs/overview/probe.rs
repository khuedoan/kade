//! Count completed preview paints by tab, independent of the number of terminal panes.

use kade_protocol::WindowId;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct Paints(Rc<RefCell<Draw>>);

#[derive(Default)]
struct Draw {
    counts: BTreeMap<WindowId, u64>,
    #[cfg(feature = "visual-tests")]
    reference: bool,
}

pub(super) struct Counter {
    paints: Paints,
    tab: WindowId,
}

impl PartialEq for Counter {
    fn eq(&self, other: &Self) -> bool {
        self.tab == other.tab && Rc::ptr_eq(&self.paints.0, &other.paints.0)
    }
}
