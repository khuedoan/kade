use crate::components::chrome::{Pressable as _, metrics};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;

impl WorkspaceView {
    pub(crate) fn has_tab_drop_targets(&self) -> bool {
        self.tabs().len() > 1 || self.catalog().entries().nth(1).is_some()
    }
}
