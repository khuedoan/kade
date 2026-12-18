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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_with_queued_work_releases_waiters_even_if_the_session_lives() {
        let (inbox, _output) = Inbox::new();
        let requests = inbox.requests();
        let (reply, response) = mpsc::sync_channel(1);
        requests.send(Request::ControlStatus(reply)).unwrap();

        drop(inbox);
        assert_eq!(response.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert!(requests.send(Request::Wake).is_err());
    }

    #[test]
    fn waking_a_busy_pane_keeps_its_next_request() {
        let (sender, inbox) = flume::bounded(1);
        let requests = Requests(sender.downgrade());
        requests.send(Request::Detach(42)).unwrap();

        assert!(requests.wake());
        assert!(matches!(inbox.try_recv(), Ok(Request::Detach(42))));

        assert!(requests.wake());
        assert!(matches!(inbox.try_recv(), Ok(Request::Wake)));

        drop(inbox);
        assert!(!requests.wake());
    }

    #[test]
    fn lean_service_order() {
        let traces = include_str!("../../../tests/fixtures/service-order.txt");
        assert_eq!(traces.lines().count(), 5);
        for line in traces.lines() {
            let [requests, output, expected]: [&str; 3] = line
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            let (mut inbox, pty) = Inbox::new();
            for id in 0..requests.parse().unwrap() {
                inbox.requests().try_send(Request::Detach(id)).unwrap();
            }
            for byte in 0..output.parse().unwrap() {
                pty.try_send(Output::Display([byte].into())).unwrap();
            }
            let actual: String = (0..inbox.requests.len() + pty.len())
                .map(|_| match inbox.next(true, Duration::ZERO) {
                    Request::Detach(_) => 'r',
                    Request::Output(Output::Display(_)) => 'o',
                    _ => panic!("unexpected service decision in {line}"),
                })
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn lean_flow_traces() {
        let traces = include_str!("../../../tests/fixtures/flow.tsv");
        assert_eq!(traces.lines().count(), 16);

        for line in traces.lines() {
            let [turn, request, bytes, space, expected]: [&str; 5] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();

            let (mut inbox, pty) = Inbox::new();
            inbox.output_turn = turn.parse().unwrap();

            if request.parse().unwrap() {
                inbox.requests().send(Request::Detach(7)).unwrap();
            }

            if bytes.parse().unwrap() {
                pty.send(Output::Display([8].into())).unwrap();
            }

            let read_output = space.parse().unwrap();
            match expected {
                "wait" => assert!(inbox.ready(read_output).is_none(), "{line}"),
                "request" => {
                    assert!(
                        matches!(inbox.next(read_output, Duration::ZERO), Request::Detach(7)),
                        "{line}"
                    );
                    assert!(inbox.output_turn);
                }
                "output" => {
                    assert!(
                        matches!(inbox.next(read_output, Duration::ZERO), Request::Output(Output::Display(b)) if *b == [8]),
                        "{line}"
                    );
                    assert!(!inbox.output_turn);
                }
                _ => panic!("Invalid service decision in {line}"),
            }

            assert_eq!(
                !pty.is_empty(),
                bytes == "true" && expected != "output",
                "{line}"
            );
            assert_eq!(
                !inbox.requests.is_empty(),
                request == "true" && expected != "request",
                "{line}"
            );
        }
    }
}
