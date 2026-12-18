//! Apply backpressure to the PTY reader without stopping the pane's control loop.

use super::{Error, Output, Request, Result};
use flume::{Receiver, Selector, Sender, TryRecvError, TrySendError, WeakSender};
use std::result;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

// Flume retains queued requests while any sender survives. A waiting caller
// must release its sender or its own queued reply can keep it blocked forever.
#[derive(Clone)]
pub(super) struct Requests(WeakSender<Request>);

impl Requests {
    pub(super) fn send(&self, request: Request) -> Result<()> {
        self.0
            .upgrade()
            .and_then(|sender| sender.send(request).ok())
            .ok_or(Error::Ended)
    }

    pub(super) fn call<T>(&self, request: impl FnOnce(SyncSender<T>) -> Request) -> Result<T> {
        let (reply, receive) = mpsc::sync_channel(1);
        self.send(request(reply))?;

        receive.recv().map_err(|_| Error::Ended)
    }

    pub(super) fn try_send(&self, request: Request) -> result::Result<(), TrySendError<Request>> {
        match self.0.upgrade() {
            Some(sender) => sender.try_send(request),
            None => Err(TrySendError::Disconnected(request)),
        }
    }

    pub(super) fn wake(&self) -> bool {
        !matches!(
            self.try_send(Request::Wake),
            Err(TrySendError::Disconnected(_))
        )
    }
}

pub(super) struct Inbox {
    requests: Receiver<Request>,
    control: Sender<Request>,
    output: Receiver<Output>,
    output_turn: bool,
}

impl Inbox {
    pub(super) const OUTPUT_CAPACITY: usize = 16;

    pub(super) fn new() -> (Self, Sender<Output>) {
        let (control, requests) = flume::bounded(128);
        let (pty, output) = flume::bounded(Self::OUTPUT_CAPACITY);

        (
            Self {
                requests,
                control,
                output,
                output_turn: false,
            },
            pty,
        )
    }

    pub(super) fn requests(&self) -> Requests {
        Requests(self.control.downgrade())
    }

    pub(super) fn next(&mut self, read_output: bool, timeout: Duration) -> Request {
        let request = self.ready(read_output).unwrap_or_else(|| {
            let selector =
                Selector::new().recv(&self.requests, |r| r.expect("the inbox owns a sender"));
            let selector = if read_output {
                selector.recv(&self.output, |r| {
                    r.map_or(Request::OutputClosed, Request::Output)
                })
            } else {
                selector
            };

            selector.wait_timeout(timeout).unwrap_or(Request::Wake)
        });

        self.output_turn = !matches!(request, Request::Output(_));
        request
    }

    fn ready(&self, read_output: bool) -> Option<Request> {
        if !read_output {
            return self.requests.try_recv().ok();
        }

        if !self.output_turn
            && let Ok(request) = self.requests.try_recv()
        {
            return Some(request);
        }

        match self.output.try_recv() {
            Ok(bytes) => Some(Request::Output(bytes)),
            Err(TryRecvError::Disconnected) => Some(Request::OutputClosed),
            Err(TryRecvError::Empty) => self.requests.try_recv().ok(),
        }
    }
}
