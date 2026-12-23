//! One terminal shown in a window.

use crate::blocks::terminal::Emulator;
use crate::session::InputSender;
#[cfg(feature = "scene")]
use crate::session::SceneViewer;
use crate::workspace::grid::{CursorBlink, ScrollBar};
use gpui::{Bounds, Pixels, Size};
use kade_client::terminal::ScreenStatus as Status;
use kade_protocol::ProcessRef;
use kade_protocol::terminal::{Activity, Claim, ControlState, Input};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(crate) struct Pane {
    pub(crate) terminal_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(crate) terminal_insets: Size<f32>,
    pub(crate) minimum_title_width: f32,

    pub(crate) resource: String,
    pub(crate) process: Option<ProcessRef>,
    pub(crate) title: String,
    pub(crate) reported_activity: Option<Activity>,
    pub(crate) activity_detail: String,
    pub(crate) private_input: bool,

    pub(crate) terminal: Option<Box<Emulator>>,
    pub(crate) blink: CursorBlink,
    pub(crate) scrollbar: ScrollBar,

    pub(crate) tx: Option<InputSender>,
    #[cfg(feature = "scene")]
    pub(crate) scene_viewer: Option<SceneViewer>,
    pub(crate) status: Status,
    pub(crate) connect_notice_at: Instant,

    pub(crate) input_paused: bool,
    pub(crate) control: Option<ControlState>,
    pub(crate) claim_key: [u8; 16],
}
