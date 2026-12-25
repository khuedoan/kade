#![no_main]

use kade_protocol::api::activity::ActivityDecoder;
use kade_protocol::api::block::BlockEvent;
use kade_protocol::api::catalog::CatalogDecoder;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing;
use kade_protocol::api::framing::{COMMAND, MAX_SEND_BYTES};
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_protocol::terminal::{
    self, Address, AttachRequest, Decoder, Event, FocusMode, Position, ResumeRequest,
    SnapshotMarker,
};
use libfuzzer_sys::fuzz_target;

fn snapshot(bytes: &[u8]) {
    let Some(spans) = terminal::snapshot_spans(bytes) else {
        return;
    };

    let mut decoder = Decoder::default();
    let mut start = 0;
    for (end, marker) in spans {
        let part = &bytes[start..end];
        assert!(part.len() <= terminal::SNAPSHOT_RECORD_LIMIT);
        for chunk in part.chunks(FRAME_LIMIT) {
            assert!(decoder.receive(b'k', chunk.to_vec()).unwrap().is_none());
        }

        let Some(Event::Snapshot(kind, record)) = decoder.receive(marker, vec![]).unwrap() else {
            panic!("snapshot marker did not complete a record");
        };
        assert_eq!(record, part);

        if start == 0 {
            assert_eq!(kind, SnapshotMarker::Screen);
            assert_eq!(
                terminal::uses_default_cursor(&record),
                terminal::uses_default_cursor(bytes)
            );
        } else if marker == b'd' {
            assert_eq!(kind, SnapshotMarker::End);
            assert_eq!(end, bytes.len());
        } else {
            assert_eq!(kind, SnapshotMarker::History);
        }

        start = end;
    }

    assert_eq!(start, bytes.len());
}

fuzz_target!(|bytes: &[u8]| {
    snapshot(bytes);

    if let Ok(request) = AttachRequest::decode(bytes) {
        assert_eq!(request.encode(), bytes);
    }

    if let Ok(ResumeRequest {
        name,
        position,
        mode,
    }) = ResumeRequest::decode(bytes)
    {
        assert_eq!(position.request(name, mode), bytes);
    }

    let mut input = bytes;
    let mut catalog = CatalogDecoder::default();
    let mut activity = ActivityDecoder::default();
    let mut terminal = Decoder::default();

    while let Ok((op, payload)) = frame::read_frame(&mut input) {
        assert!(payload.len() <= FRAME_LIMIT);
        let mut encoded = Vec::new();
        frame::write_frame(&mut encoded, op, &payload).unwrap();
        let end = bytes.len() - input.len();
        assert_eq!(encoded, bytes[end - encoded.len()..end]);

        if op == COMMAND {
            let mut rest = input;
            if let Ok(body) = frame::read_message(&mut rest, payload.clone()) {
                if let Ok(ApiRequest::Block(BlockRequest::Event {
                    event: BlockEvent::Text(text),
                    ..
                })) = framing::read_command(&mut &*input, payload.clone())
                {
                    assert!(text.len() <= MAX_SEND_BYTES);
                }
                encoded.clear();
                frame::write_message(&mut encoded, COMMAND, &body).unwrap();
                let end = bytes.len() - rest.len();
                assert_eq!(encoded, bytes[end - encoded.len()..end]);
            }
        }

        match catalog.receive(op, &payload) {
            Ok(Some(snapshot)) => assert_eq!(snapshot.catalog.protocol, WORKSPACE_PROTOCOL),
            Ok(None) => (),
            Err(_) => catalog = CatalogDecoder::default(),
        }

        if activity.receive(op, &payload).is_err() {
            activity = ActivityDecoder::default();
        }

        if terminal.receive(op, payload).is_err() {
            terminal = Decoder::default();
        } else if let Some(position) = terminal.position() {
            assert_eq!(Position::decode(&position.encode()).unwrap(), position);

            let process = Address::decode(&[1; 48]).unwrap();
            let request = terminal.reconnect_request(process, "pane").unwrap();
            assert_eq!(
                request,
                AttachRequest::Resume {
                    process,
                    request: ResumeRequest {
                        name: "pane",
                        position,
                        mode: FocusMode::Watch
                    }
                }
            );
            assert_eq!(AttachRequest::decode(&request.encode()).unwrap(), request);
        }
    }
});
