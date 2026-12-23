//! One terminal shown in a window.

use crate::blocks::terminal::Emulator;
use crate::session::InputSender;
#[cfg(feature = "scene")]
use crate::session::SceneViewer;
use crate::workspace::grid::{CursorBlink, ScrollBar};
use gpui::{Bounds, Pixels, Size};
use kade_client::terminal::ScreenStatus as Status;
use kade_protocol::ProcessRef;
use kade_protocol::api::block::TerminalBinding;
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

impl Pane {
    pub(crate) fn can_claim(&self, claim: Claim) -> bool {
        match self.status {
            Status::Connecting => self.tx.as_ref().is_some_and(|tx| match claim {
                Claim::Request => !tx.wants_control(),
                Claim::Release => tx.wants_control(),
                Claim::Take => false,
            }),
            Status::Live => {
                claim != Claim::Release
                    || self
                        .control
                        .is_some_and(|state| state != ControlState::Watching)
            }
            Status::Dormant | Status::Backpressure | Status::Disconnected | Status::Closed(_) => {
                false
            }
        }
    }

    pub(crate) fn claim(&mut self, claim: Claim) {
        self.send(Input::ClaimControl(claim, self.claim_key));
    }

    pub(crate) fn binding(&self) -> Option<TerminalBinding> {
        Some(TerminalBinding {
            name: self.resource.clone(),
            process: self.process?,
        })
    }

    pub(crate) fn screen(&self) -> Option<&Emulator> {
        self.terminal.as_deref()
    }

    pub(crate) fn screen_mut(&mut self) -> Option<&mut Emulator> {
        self.terminal.as_deref_mut()
    }

    pub(crate) fn activity(&self) -> Activity {
        self.reported_activity.unwrap_or_default()
    }

    pub(crate) fn waiting_for_control(&self) -> bool {
        matches!(self.status, Status::Connecting)
            && self.tx.as_ref().is_some_and(InputSender::wants_control)
    }

    pub(crate) fn connection_delay(&self) -> Option<Duration> {
        if !matches!(self.status, Status::Connecting) || self.waiting_for_control() {
            return None;
        }

        self.connect_notice_at
            .checked_duration_since(Instant::now())
    }

    pub(crate) fn message(&self) -> Option<&str> {
        if self.input_paused && self.status.has_screen() {
            Some("Input interrupted. Press Esc to resume or Ctrl+C to cancel the command.")
        } else if self.waiting_for_control() {
            Some("Waiting for the screen to request control…")
        } else if self
            .terminal
            .as_ref()
            .is_some_and(|screen| screen.copy_pending())
        {
            Some("Loading scrollback to copy…")
        } else if self.connection_delay().is_some() {
            None
        } else {
            match &self.status {
                Status::Connecting => Some("Connecting…"),
                Status::Dormant | Status::Live => None,
                Status::Backpressure => Some("Input queue full"),
                Status::Disconnected => Some("Terminal disconnected"),
                Status::Closed(reason) => Some(reason),
            }
        }
    }

    pub(crate) fn automatic_label(&self) -> Option<&str> {
        self.terminal
            .as_ref()
            .and_then(|terminal| terminal.pane_name())
    }

    pub(crate) fn report_focus(&mut self, focused: bool) -> bool {
        self.send(Input::FocusReport(focused))
    }

    pub(crate) fn send(&mut self, input: Input) -> bool {
        if input.requests_focus() || matches!(input, Input::Focus) {
            self.blink.reset();
        }

        let Some(tx) = &mut self.tx else { return false };

        let result = tx.try_send(input);
        self.status.sent(result)
    }
}
