//! Time the production host and emulator with an in-memory transport.
use super::rig::Host;
use super::{OUTPUT_QUEUE, Output, Request};
use crate::blocks::terminal::stream::Filter;
use kade_protocol::terminal::{AttachMode, Decoder, Event};
use kade_terminal::{Emulator, FrameUpdate};
use std::time::{Duration, Instant};

fn report(name: &str, mut samples: Vec<Duration>) {
    samples.sort_unstable();
    let percentile = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
    println!(
        "{name} n={} p50={:.3?} p95={:.3?}",
        samples.len(),
        percentile(50),
        percentile(95)
    );
}

fn attach(lines: usize) {
    let mut host = Host::new(1);
    for _ in 0..lines {
        host.step(Request::Output(Output::Display(
            b"terminal output\r\n".as_slice().into(),
        )));
    }
    let mut capture = Vec::new();
    let mut restore = Vec::new();
    let mut total = Vec::new();
    for i in 0..105 {
        let start = Instant::now();
        let mut link = host.attach(AttachMode::Watch);
        let captured = Instant::now();
        let bytes = link.initial.len();
        let mut decoder = Decoder::default();
        let mut view = Emulator::try_new().unwrap();
        for event in link.receive(&mut decoder, usize::MAX) {
            view.apply(event).unwrap();
        }
        let restored = Instant::now();
        let frame = view.frame(restored).unwrap();
        let end = Instant::now();
        assert!(matches!(frame, FrameUpdate::Ready(_)));
        assert!(decoder.position().is_some());
        host.step(Request::Detach(link.id));
        if i == 0 {
            println!("lines={lines} wire_bytes={bytes}");
        }
        if i >= 5 {
            capture.push(captured - start);
            restore.push(restored - captured);
            total.push(end - start);
        }
    }
    report("capture + encode", capture);
    report("decode + restore", restore);
    report("through first frame", total);
}

fn fanout(bytes: usize, stalled: bool) {
    let mut host = Host::new(1);
    let mut fast = host.attach(AttachMode::Watch);
    let mut slow = stalled.then(|| host.attach(AttachMode::Watch));
    let mut evictions = 0;
    let mut view = Emulator::try_new().unwrap();
    let mut decoder = Decoder::default();
    for event in fast.receive(&mut decoder, usize::MAX) {
        view.apply(event).unwrap();
    }
    let input = vec![b'x'; bytes];
    let (output, frames) = flume::unbounded();
    let mut filter = Filter::new(output);
    let mut samples = Vec::new();
    for i in 0..4 * OUTPUT_QUEUE {
        filter.write(&input).unwrap();
        let batch = frames.drain();
        let start = Instant::now();
        for frame in batch {
            host.step(Request::Output(frame));
        }
        let mut delivered = 0;
        for event in fast.receive(&mut decoder, usize::MAX) {
            let Event::Output(data) = &event else {
                panic!("unexpected live frame")
            };
            delivered += data.len();
            view.apply(event).unwrap();
        }
        let elapsed = start.elapsed();
        assert_eq!(delivered, bytes);
        if i >= OUTPUT_QUEUE {
            samples.push(elapsed);
        }
        if let Some(watcher) = &slow
            && watcher.output.is_disconnected()
        {
            assert!(watcher.delivery.lagged());
            evictions += 1;
            slow = Some(host.attach(AttachMode::Watch));
        }
    }
    assert_eq!(evictions > 0, stalled);
    println!("bytes={bytes} stalled={stalled} evictions={evictions}");
    report("publish + fast apply", samples);
}

#[test]
#[ignore = "run with just bench-attachment"]
fn attachment_latency() {
    for lines in [0, 48, 1000, 10_000] {
        attach(lines);
    }
    for bytes in [64, 4096, 16_384, 65_536] {
        fanout(bytes, false);
        fanout(bytes, true);
    }
}
