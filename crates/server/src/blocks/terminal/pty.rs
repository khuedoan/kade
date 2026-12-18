//! Keep PTY reads independent of blocked writes and child supervision.
use super::reader::{Cancellable, ReaderPoll};
use super::{FRAME_LIMIT, INPUT_QUEUE, Output, PtyInput, Requests, stream, writer};
use flume::Sender;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{self, SyncSender};
use std::thread;

pub(super) fn start(
    mut reader: Box<dyn Read + Send>,
    mut writer: Box<dyn Write + Send>,
    output: Sender<Output>,
    requests: Requests,
    reader_poll: Arc<ReaderPoll>,
) -> SyncSender<PtyInput> {
    let (input, pending_input) = mpsc::sync_channel(INPUT_QUEUE);
    let backlog = output.clone();
    let mut filter = stream::Filter::new(output);
    thread::spawn(move || {
        let mut buf = [0; FRAME_LIMIT];

        let write_poll = Arc::clone(&reader_poll);
        thread::spawn(move || {
            let mut writer = Cancellable {
                writer: &mut writer,
                poll: &write_poll,
            };
            writer::write_input(&mut writer, pending_input, &requests);
        });

        loop {
            let n = reader_poll.gather(&mut reader, &mut buf, || backlog.is_empty());

            if n == 0 || filter.write(&buf[..n]).is_err() {
                break;
            }
        }

        drop(filter.finish());
    });

    input
}
