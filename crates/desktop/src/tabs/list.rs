//! Tabs available from a window.

use super::TabSelection;
use kade_protocol::api::window::WindowView;
use kade_protocol::{SessionId, WindowId};

#[derive(Clone, Copy)]
pub(crate) struct ListedTab<'tab> {
    pub(crate) target: WindowId,
    pub(crate) label: &'tab str,
    pub(crate) name: &'tab str,
    pub(crate) directory: Option<&'tab str>,
    pub(crate) program: Option<&'tab str>,

    pub(crate) index: Option<usize>,
    pub(crate) hosted: Option<&'tab WindowView>,
    pub(crate) session: Option<SessionId>,
}
