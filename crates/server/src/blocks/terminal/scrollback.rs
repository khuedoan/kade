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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn lean_restore_text() {
        fn decode(codes: &str) -> String {
            codes
                .split(',')
                .filter(|code| *code != "-")
                .map(|code| char::from_u32(code.parse().unwrap()).unwrap())
                .collect()
        }

        let traces = include_str!("../../../tests/fixtures/scrollback.tsv");
        assert_eq!(traces.lines().count(), 46);

        for trace in traces.lines() {
            let [input, padding, retained]: [&str; 3] =
                trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let padding: usize = padding.parse().unwrap();

            for (fill, rendered) in [("x", "x"), ("\n", "\r\n")] {
                let mut input = decode(input);
                input.push_str(&fill.repeat(padding));

                let mut expected = decode(retained);
                expected.push_str(&rendered.repeat(padding));
                expected.push_str("\r\n[Kade restored previous output]\r\n");

                let (mut inbox, output) = Inbox::new();
                restore(&input, &output);

                assert_eq!(
                    output.len(),
                    expected.len().div_ceil(FRAME_LIMIT),
                    "{trace}"
                );
                assert!(output.len() <= 9, "{trace}");

                for chunk in expected.as_bytes().chunks(FRAME_LIMIT) {
                    let Request::Output(Output::Display(data)) = inbox.next(true, Duration::ZERO)
                    else {
                        panic!("expected only display text for {trace}");
                    };

                    assert_eq!(&*data, chunk, "{trace}");
                }
            }
        }
    }

    #[test]
    fn replay_cannot_issue_terminal_commands() {
        let visible = display("first\nsecond\x1b]52;c;test\x07\u{9b}");
        assert_eq!(
            visible,
            b"first\r\nsecond]52;c;test\r\n[Kade restored previous output]\r\n"
        );
    }
}
