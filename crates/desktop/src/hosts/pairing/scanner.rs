//! Capture only while the invite field owns the scan task. Frames stay in memory.
use crate::actions::{ConnectionEntry, HostTask, Page, Palette};
use crate::window::overlay::Overlay;
use anyhow::{Context as _, Result, bail};

const WIDTH: usize = 640;
const HEIGHT: usize = 480;

impl Overlay {
    pub(crate) fn stop_camera(&mut self) {
        if let Some(palette) = self.palette.as_mut().filter(|palette| palette.scanning()) {
            palette.host_task = HostTask::Idle;
            palette.notice = None;
        }
    }
}
