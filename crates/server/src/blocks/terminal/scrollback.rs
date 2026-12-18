use super::{FRAME_LIMIT, Inbox, Output, Request, TerminalProcess};
use flume::Sender;
use std::sync::mpsc;
use std::time::Instant;

const BYTES: usize = 64 * 1024;
const MARKER: &str = "\r\n[Kade restored previous output]\r\n";

pub(super) fn capture(engine: Option<&kade_terminal::Engine>) -> Option<String> {
    engine?.scrollback::<BYTES>()
}

fn display(text: &str) -> Vec<u8> {
    let start = text.ceil_char_boundary(text.len().saturating_sub(BYTES));
    let tail = &text[start..];

    let mut display = String::with_capacity(tail.len() + MARKER.len());
    for ch in tail.chars() {
        match ch {
            '\n' => display.push_str("\r\n"),
            _ if ch.is_control() => (),
            _ => display.push(ch),
        }
    }

    display.push_str(MARKER);
    display.into_bytes()
}

pub(super) fn restore(text: &str, output: &Sender<Output>) {
    const {
        assert!(
            2 * BYTES + MARKER.len() <= Inbox::OUTPUT_CAPACITY * FRAME_LIMIT,
            "Restored history must fit in the empty PTY queue"
        );
    }

    for chunk in display(text).chunks(FRAME_LIMIT) {
        output
            .try_send(Output::Display(chunk.into()))
            .expect("The new PTY queue has a receiver and space for all restored history");
    }
}

impl TerminalProcess {
    pub(crate) fn shutdown_scrollback(&self, deadline: Instant) -> Option<String> {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let (send, recv) = mpsc::sync_channel(1);
        self.requests.try_send(Request::Scrollback(send)).ok()?;
        recv.recv_timeout(remaining).ok()?
    }
}
