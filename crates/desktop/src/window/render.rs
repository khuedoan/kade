pub(crate) mod cache;

use super::{Desktop, pointer, titlebar};
use crate::components::chrome::Pressable as _;
use crate::settings::Settings;
use gpui::prelude::*;

impl Settings {
    pub(crate) fn sidebar_on_right(&self) -> bool {
        self.config.workspace.sidebar_position == kade_config::SidebarPosition::Right
    }
}
