//! Compare the wire decoder with Lean and observe input at the receiving PTY.

use crate::fixture::{self, Host};
use kade_protocol::api::block::BlockEvent;
use kade_protocol::api::framing::{COMMAND, MAX_SEND_BYTES};
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::frame::{self, FRAME_LIMIT};
use std::net::Shutdown;
use std::{fs, iter};

#[test]
fn lean_chunk_traces() {
    for (index, line) in include_str!("../fixtures/chunks.tsv").lines().enumerate() {
        let [full, tail, ended, expected] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let tail = tail
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().unwrap());
        let sizes = iter::repeat_n(FRAME_LIMIT, full.parse().unwrap()).chain(tail);

        let mut wire = Vec::new();
        let mut payload = Vec::new();
        for (letter, length) in (b'a'..=b'z').cycle().skip(index).zip(sizes) {
            let bytes = vec![letter; length];
            frame::write_frame(&mut wire, b'i', &bytes).unwrap();
            payload.extend(bytes);
        }
        if ended.parse().unwrap() {
            frame::write_frame(&mut wire, b'x', &[]).unwrap();
        }

        let mut reader = wire.as_slice();
        let decoded = frame::read_message(&mut reader, Vec::new());
        if expected == "-" {
            assert!(decoded.is_err(), "accepted {line}");
        } else {
            assert_eq!(payload.len(), expected.parse::<usize>().unwrap());
            assert!(decoded.unwrap() == payload, "changed {line}");
            assert_eq!(reader, b"");
        }
    }
}

#[test]
fn only_complete_valid_input_reaches_the_pty() {
    let host = Host::new();
    let name = host.job(
        r#"cd "$1"; stty raw -echo; touch ready; exec cat >received"#,
        &[],
    );
    fixture::wait_for("raw terminal", || host.path("ready").exists().then_some(()));

    let received_text = "é\"".repeat(MAX_SEND_BYTES / 3);
    let mut received = Vec::new();
    for (text, end, valid) in [
        ("a".repeat(FRAME_LIMIT), false, false),
        ("b".repeat(MAX_SEND_BYTES + 1), true, false),
        (received_text, true, true),
    ] {
        let command = ApiRequest::Block(BlockRequest::Event {
            process: host.process(&name),
            event: BlockEvent::Text(text.clone()),
        });
        let json = serde_json::to_vec(&command).unwrap();
        let mut stream = host.open(COMMAND, &[]);
        for bytes in json.chunks(FRAME_LIMIT) {
            frame::write_frame(&mut stream, b'i', bytes).unwrap();
        }
        if end {
            frame::write_frame(&mut stream, b'x', &[]).unwrap();
        } else {
            stream.shutdown(Shutdown::Write).unwrap();
        }
        let (reply, reason) = frame::read_frame(&mut stream).unwrap();
        if valid {
            assert_eq!((reply, reason), (b'x', Vec::new()));
            received.extend_from_slice(text.as_bytes());
        } else {
            assert_eq!(reply, b'e');
        }
    }

    let end = "end-of-input";
    host.run(&["send", &name, end]);
    received.extend_from_slice(end.as_bytes());
    let actual = fixture::wait_for("all input delivered", || {
        fs::read(host.path("received"))
            .ok()
            .filter(|b| b.ends_with(end.as_bytes()))
    });

    assert_eq!(actual.len(), received.len());
    assert!(actual == received, "changed or reordered input at the PTY");
}
