//! Combine the application's report with input mode from the controlling PTY.

use super::Pane;
use crate::program_status::{Records, Report};
use serde::Serialize;
use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default, Serialize)]
pub(super) struct Status {
    #[serde(skip)]
    records: Records,
    #[serde(flatten)]
    program: Map<String, Value>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    private_input: bool,
    #[serde(skip)]
    last_sample: Option<Instant>,
}

impl Status {
    pub(super) fn bytes(&self) -> Arc<[u8]> {
        serde_json::to_vec(self)
            .expect("serialize pane status")
            .into()
    }

    pub(super) fn update(&mut self, report: Report) -> Option<Arc<[u8]>> {
        let updated = self.records.apply(report)?;
        if updated == self.program {
            return None;
        }

        self.program = updated;
        Some(self.bytes())
    }
}

impl Pane {
    fn watches_input(&self) -> bool {
        self.lifecycle.pty().is_some() && self.block.viewers.iter().any(|viewer| !viewer.plain)
    }

    pub(super) fn poll_timeout(&self) -> Duration {
        // A program can turn echo off without writing a prompt. Match Ghostty's
        // termios interval only while a viewer can display pending input.
        if self.watches_input() {
            self.block
                .status
                .last_sample
                .map_or(Duration::ZERO, |sample| {
                    Duration::from_millis(200).saturating_sub(sample.elapsed())
                })
        } else {
            Duration::from_secs(1)
        }
    }

    pub(super) fn refresh_input_mode(&mut self, request: &super::Request) {
        use super::{Output, Request};

        match request {
            Request::Attach(registration) if registration.start != super::ViewStart::Plain => {}
            Request::Output(Output::Display(_)) if self.watches_input() => {}
            _ if self.poll_timeout().is_zero() => {}
            _ => return,
        }

        self.block.status.last_sample = Some(Instant::now());
        let Some(mode) = self.lifecycle.pty().and_then(|master| master.get_termios()) else {
            return;
        };

        // Raw terminal applications also disable echo but still need composition.
        let private = mode.local_flags.bits() & (libc::ICANON | libc::ECHO) == libc::ICANON;
        if self.block.status.private_input != private {
            self.block.status.private_input = private;
            self.block.broadcast_status(self.block.status.bytes());
        }
    }
}
