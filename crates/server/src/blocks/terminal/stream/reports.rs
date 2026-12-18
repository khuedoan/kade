use super::{Filter, Output, Report, program_status};

#[test]
fn fragmented_reports_leave_other_terminal_sequences_intact() {
    let passthrough = b"\x1bPtext\x1b]7501;state=error\x1b\\";
    let private = b"\x1b_opaque\x1b]7501;state=blocked\x1b\\";
    let prompt = b"\x1b]133;A\x07";
    let expected = [b"AB", passthrough.as_slice(), private, prompt, b"\x1bcC"].concat();

    let source = [
        b"A\x1b]7501;state=working\x1b\\B".as_slice(),
        passthrough,
        private,
        prompt,
        b"\x1b]7577;short\x07",
        b"\x1b]7501;state=blocked:id=",
        &vec![b'x'; 4096],
        b"\x07",
        b"\x1b]7577;",
        &vec![b'x'; 20000],
        b"\x07\x1bcC\x1b]7501;?\x07",
    ]
    .concat();

    for step in 1..36 {
        let (sender, events) = flume::unbounded();
        let mut filter = Filter::new(sender);

        for bytes in source.chunks(step) {
            filter.write(bytes).unwrap();
        }
        filter.finish().unwrap();

        let mut display = Vec::new();
        let mut replies = Vec::new();
        let mut reports = Vec::new();
        let mut restarts = Vec::new();
        for event in events {
            match event {
                Output::Display(bytes) => display.extend_from_slice(&bytes),
                Output::Reply(reply) => replies.extend(reply),
                Output::Report(report) => reports.push(report),
                Output::Restart(bytes) => restarts.push(bytes),
            }
        }

        assert_eq!(display, expected);
        assert_eq!(replies, program_status::QUERY_REPLY);
        assert!(matches!(
            reports.as_slice(),
            [Report::Status(bytes), Report::Prompt, Report::Reset] if bytes == b"state=working"
        ));
        assert_eq!(restarts, [b"short"]);
    }
}

#[test]
fn plain_and_styled_output_share_the_same_frame_limit() {
    use super::FRAME_LIMIT;
    for prefix in [b"".as_slice(), b"\x1b[1m"] {
        let (output, frames) = flume::unbounded();
        let mut filter = Filter::new(output);
        let mut bytes = vec![b'a'; FRAME_LIMIT + 1];
        bytes[..prefix.len()].copy_from_slice(prefix);
        filter.write(&bytes).unwrap();
        filter.write(b"next").unwrap();
        filter.finish().unwrap();
        for expected in [&bytes[..FRAME_LIMIT], &bytes[FRAME_LIMIT..], b"next"] {
            let Output::Display(actual) = frames.try_recv().unwrap() else {
                panic!("expected terminal output");
            };
            assert_eq!(&*actual, expected);
        }
        assert!(frames.is_empty(), "unexpected display frame");
    }
}
