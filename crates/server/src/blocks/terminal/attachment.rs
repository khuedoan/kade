use super::{
    ATTACHMENT_STALL_LIMIT, Frame, Initial, OUTPUT_QUEUE, Registration, Request, Requests,
    TerminalProcess, Viewer, ViewerInput,
};

use kade_protocol::terminal::{
    AttachMode, AttachRequest, FOCUS_REPORT, FocusMode, INTENT, Position, USER_INPUT,
};
use kade_protocol::{ErrorCode, frame};

use kade_transport::local::UnixStream;
use std::collections::VecDeque;
use std::io::Write;
use std::net::Shutdown;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use std::{io, thread};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ViewStart {
    Plain,
    Screen {
        mode: FocusMode,
        position: Option<Position>,
    },
}

impl From<AttachMode> for ViewStart {
    fn from(mode: AttachMode) -> Self {
        let mode = match mode {
            AttachMode::Active => FocusMode::Active,
            AttachMode::Watch => FocusMode::Watch,
            AttachMode::Plain => return Self::Plain,
        };
        Self::Screen {
            mode,
            position: None,
        }
    }
}

impl From<AttachRequest<'_>> for ViewStart {
    fn from(request: AttachRequest<'_>) -> Self {
        match request {
            AttachRequest::Open { mode, .. } => mode.into(),
            AttachRequest::Resume { request, .. } => Self::Screen {
                mode: request.mode,
                position: Some(request.position),
            },
        }
    }
}

impl ViewStart {
    pub(super) const fn focus(self) -> FocusMode {
        match self {
            Self::Plain => FocusMode::Active,
            Self::Screen { mode, .. } => mode,
        }
    }
}

impl TerminalProcess {
    pub(crate) fn attach(
        &self,
        stream: &mut UnixStream,
        start: ViewStart,
        restore_on_shutdown: Option<&Arc<AtomicBool>>,
    ) -> super::Result<()> {
        let mut output = stream.try_clone()?;
        let (send, receive) = flume::bounded(OUTPUT_QUEUE);
        let (done, drained) = mpsc::channel();
        let initial = self.requests.call(|reply| {
            Request::Attach(Registration {
                start,
                output: send,
                drained,
                reply,
            })
        })??;

        let id = initial.id;
        let requests = self.requests.clone();
        let output_ended = Arc::clone(&self.output_ended);
        let restart = restore_on_shutdown
            .filter(|_| start != ViewStart::Plain)
            .cloned();

        thread::spawn(move || {
            drop(send_output(
                initial,
                &mut output,
                &receive,
                &requests,
                &output_ended,
                restart.as_deref(),
            ));

            drop(output.shutdown(Shutdown::Both));
            drop(done);
            drop(requests.send(Request::Detach(id)));
        });

        while let Ok((kind, data)) = frame::read_frame(stream) {
            if kind == b'x' && data.is_empty() {
                break;
            }

            if matches!(kind, b'i' | USER_INPUT | FOCUS_REPORT | INTENT) {
                let data = if kind == INTENT {
                    let Ok(message) = frame::read_message(stream, data) else {
                        break;
                    };
                    message
                } else {
                    data
                };
                if self
                    .requests
                    .call(|accepted| {
                        Request::InputBytes(ViewerInput {
                            id,
                            kind,
                            bytes: data,
                            accepted,
                        })
                    })
                    .is_err()
                {
                    break;
                }
            } else if self.requests.send(Request::Input(id, kind, data)).is_err() {
                break;
            }
        }

        drop(self.requests.send(Request::Detach(id)));
        Ok(())
    }
}

struct AttachmentWriter<'a> {
    stream: &'a mut dyn Write,
    stalled: bool,
}

impl Write for AttachmentWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // A socket timeout can return a partial count. A write_all retry
        // would then give a stalled viewer a second full timeout.
        if self.stalled {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let start = Instant::now();
        let n = self.stream.write(data)?;
        self.stalled = n < data.len() && start.elapsed() >= ATTACHMENT_STALL_LIMIT;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn send_output(
    initial: Initial,
    output: &mut dyn Write,
    receive: &flume::Receiver<Frame>,
    requests: &Requests,
    ended: &AtomicBool,
    restart: Option<&AtomicBool>,
) -> io::Result<()> {
    let output = &mut AttachmentWriter {
        stream: output,
        stalled: false,
    };
    let delivery = initial.delivery.clone();
    initial.write(output, receive)?;
    requests.wake();

    for frame in receive {
        let Some(Frame(op, bytes)) = delivery.admit(frame) else {
            break;
        };
        if receive.len() == OUTPUT_QUEUE / 4 {
            requests.wake();
        }
        frame::write_frame(output, op, &bytes)?;
    }

    if !delivery.lagged()
        && ended.load(Ordering::Acquire)
        && !restart.is_some_and(|flag| flag.load(Ordering::Relaxed))
    {
        frame::write_frame(output, b'x', &[])?;
    } else {
        ErrorCode::AttachmentClosed.write(output, "")?;
    }

    Ok(())
}

pub(super) fn drain(viewers: VecDeque<Viewer>, timeout: Duration) {
    let writers: Vec<_> = viewers.into_iter().map(|viewer| viewer.drained).collect();
    let deadline = Instant::now() + timeout;

    for writer in writers {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if matches!(
            writer.recv_timeout(remaining),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
}
