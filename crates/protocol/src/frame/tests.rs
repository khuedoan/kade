use crate::frame::{self, FRAME_LIMIT};
use anyhow::Result;
use std::cell::Cell;
use std::io::{self, ErrorKind, Write};
use std::str::Bytes;

#[test]
fn frames_preserve_op_and_payload_at_length_boundaries() -> Result<()> {
    for op in 0..=u8::MAX {
        for len in [0, 1, 255, 256, 4096, FRAME_LIMIT] {
            let payload: Vec<_> = (op..=u8::MAX).chain(0..op).cycle().take(len).collect();
            let mut wire = Vec::new();
            frame::write_frame(&mut wire, op, &payload)?;

            let mut bytes = wire.as_slice();
            assert_eq!(frame::read_frame(&mut bytes)?, (op, payload));
            assert_eq!(bytes, b"");
        }
    }

    let oversized = u32::try_from(FRAME_LIMIT + 1)?.to_be_bytes();
    let mut wire = [b"o".as_slice(), &oversized, &[1, 2, 3]].concat();
    let mut bytes = wire.as_slice();
    let error = frame::read_frame(&mut bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(bytes, [1, 2, 3]);

    wire.clear();
    let error = frame::write_frame(&mut wire, b'o', &vec![0; FRAME_LIMIT + 1]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(wire, b"");
    Ok(())
}

#[test]
fn incomplete_headers_and_bodies_return_unexpected_eof() -> io::Result<()> {
    let mut wire = Vec::new();
    frame::write_frame(&mut wire, b'o', b"output")?;

    for end in 0..wire.len() {
        let error = frame::read_frame(&mut &wire[..end]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "end={end}");
    }
    Ok(())
}

struct Writer<'events> {
    events: Bytes<'events>,
    sent: Vec<u8>,
}

impl Writer<'_> {
    fn event(&mut self) -> io::Result<u8> {
        match self.events.next().expect("Missing I/O event") {
            b'i' => Err(ErrorKind::Interrupted.into()),
            b'b' => Err(ErrorKind::BrokenPipe.into()),
            event => Ok(event),
        }
    }
}

impl Write for Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.event()? {
            b'w' => {
                self.sent.push(bytes[0]);
                Ok(1)
            }
            b'z' => Ok(0),
            event => panic!("Unexpected write event {event}"),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        assert_eq!(self.event()?, b'f');
        Ok(())
    }
}

#[test]
fn lean_frame_writes() {
    let traces = include_str!("../../tests/fixtures/frame-writer.tsv");
    assert_eq!(traces.lines().count(), 78);
    for trace in traces.lines() {
        let [events, length, status, wakes]: [&str; 4] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let expected = match status {
            "ok" => Ok(()),
            "broken" => Err(ErrorKind::BrokenPipe),
            "zero" => Err(ErrorKind::WriteZero),
            _ => panic!("Unexpected status in {trace}"),
        };

        let wire = b"o\x00\x00\x00\x03abc";
        let sent = &wire[..length.parse::<usize>().unwrap()];
        let write = |writer: &mut dyn Write| frame::write_frame(writer, b'o', b"abc");

        for paired in [false, true] {
            let mut sink = Writer {
                events: events.bytes(),
                sent: Vec::new(),
            };
            let wakeups = Cell::new(0);
            let result = if paired {
                write(&mut frame::paired_writer(&mut sink, |_| {
                    wakeups.set(wakeups.get() + 1);
                }))
            } else {
                write(&mut sink)
            };

            assert_eq!(
                result.map_err(|e| e.kind()),
                expected,
                "{trace}, paired={paired}"
            );
            assert_eq!(sink.events.next(), None, "{trace}");
            assert_eq!(sink.sent, sent, "{trace}");
            assert_eq!(
                wakeups.get(),
                if paired { wakes.parse().unwrap() } else { 0 },
                "{trace}"
            );
        }
    }
}

#[test]
fn zero_progress_wakes_the_reader_only_if_there_was_data() -> Result<()> {
    let wakeups = Cell::new(0);
    let mut partial_header = [0; 2];
    let mut writer =
        frame::paired_writer(&mut partial_header[..], |_| wakeups.set(wakeups.get() + 1));

    assert_eq!(writer.write(b"")?, 0);
    assert_eq!(wakeups.get(), 0);

    let error = frame::write_frame(&mut writer, b'o', b"abc").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::WriteZero);
    assert_eq!(wakeups.get(), 1);
    Ok(())
}
