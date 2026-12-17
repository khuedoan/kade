use super::{Change, InputBatch, Message, Submission, Viewport};
use crate::terminal::{QueuedInput, viewer};
use kade_protocol::terminal::{Claim, Geometry, GridSize, Input};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn replay(written: &Arc<AtomicUsize>) -> Message {
    let keys = (*b"ab").map(|key| Input::UserBytes(vec![key]));
    let submission = Submission {
        batch: InputBatch::Replay(Vec::from(keys)),
        turn: None,
        written: Some(Arc::clone(written)),
    };

    Message::Input(QueuedInput::new(2, 2, submission).expect("the generation is active"))
}

#[test]
fn deliver_the_viewport_before_keys_and_count_only_completed_batches() -> io::Result<()> {
    let written = Arc::default();
    let mut viewport = Viewport::default();
    viewport.update(2, Change::Applied);
    let mut seen = Vec::new();

    replay(&written).deliver(2, viewport, |input| {
        assert_eq!(written.load(Ordering::Acquire), 0, "batch is incomplete");
        match input {
            Input::SnapshotApplied => seen.push(b'+'),
            Input::UserBytes(bytes) => seen.extend(bytes),
            _ => panic!("unexpected input"),
        }
        Ok(())
    })?;

    assert_eq!(seen, b"+ab");
    assert_eq!(written.load(Ordering::Acquire), 1);
    Ok(())
}

#[test]
fn a_late_exit_cannot_close_a_new_viewer_of_the_same_pane() {
    let (tx, _first) = viewer::channel(crate::test_pane(1));
    let old = tx.viewer();
    assert_eq!(old.active_pane(), Some(crate::test_pane(1)));
    drop(tx);
    let (next, _second) = viewer::channel(crate::test_pane(1));
    let new = next.viewer();
    assert_eq!(new.active_pane(), Some(crate::test_pane(1)));
    assert_eq!(old.active_pane(), None);
}

#[test]
fn a_lost_mouse_gesture_does_not_pause_keyboard_input() {
    use kade_protocol::terminal::{Intent, MouseAction, MouseButton};

    let (mut tx, _driver) = viewer::channel(crate::test_pane(1));
    for action in [
        MouseAction::Press(MouseButton::Left),
        MouseAction::Motion(Some(MouseButton::Left)),
        MouseAction::Release(MouseButton::Left),
    ] {
        let mouse = Intent::Mouse {
            action,
            position: (5., 7.),
            modifiers: 0,
        };
        tx.try_send(Input::Intent(mouse.into())).unwrap();
    }

    assert!(!tx.interrupt());
}

#[test]
fn a_resolved_launch_discards_opening_keys_and_rejoins_with_new_input() -> io::Result<()> {
    use crate::host::Host;
    use crate::terminal::InputError;
    use crate::terminal::viewer::{Event, Reader};
    use std::sync::mpsc;

    let (events, received) = mpsc::channel();
    let (mut tx, driver) = viewer::channel(crate::test_pane(1));
    let reader = Reader {
        pane: driver.pane,
        host: &Host::local("test".into(), || unreachable!()),
        name: "pending",
        emit: |event| events.send(event).is_ok(),
    };
    let key = |byte| Input::UserBytes(vec![byte]);
    tx.try_send(key(b'a')).unwrap();

    reader.discard_early_input().unwrap();
    let active = reader.pane.generation.load(Ordering::Acquire);
    assert!(matches!(
        tx.try_send(key(b'b')),
        Err(InputError::Connecting)
    ));
    assert!(matches!(received.try_recv(), Ok(Event::Reconnecting)));
    assert!(tx.interrupt(), "the first key was not acknowledged");
    tx.screen_ready(active).unwrap();
    tx.try_send(key(b'c')).unwrap();

    let mut delivered = Vec::new();
    while let Ok(message) = driver.inputs.messages.try_recv() {
        message.deliver(active, Viewport::default(), |input| {
            let Input::UserBytes(bytes) = input else {
                panic!("unexpected input");
            };
            delivered.extend(bytes);
            Ok(())
        })?;
    }

    assert_eq!(delivered, b"c");
    assert!(!tx.interrupt(), "new input was delivered");
    Ok(())
}

#[test]
fn lost_and_superseded_writes_remain_unconfirmed() -> io::Result<()> {
    let written = Arc::default();
    let result = replay(&written).deliver(2, Viewport::default(), |_| {
        Err(io::ErrorKind::BrokenPipe.into())
    });
    assert_eq!(
        result.expect_err("stream write failed").kind(),
        io::ErrorKind::BrokenPipe
    );

    replay(&written).deliver(3, Viewport::default(), |_| panic!("stale key"))?;

    assert_eq!(written.load(Ordering::Acquire), 0);
    Ok(())
}

/// The reader keeps a healthy socket open until the host closes its side.
#[test]
fn a_failed_fence_asks_the_host_to_close_the_attachment() -> io::Result<()> {
    use crate::host::order::Order;
    use crate::terminal::viewer::Writer;
    use kade_protocol::frame;
    use kade_protocol::terminal::INPUT_FENCE;
    use kade_transport::local::UnixStream;

    let (client, mut host) = UnixStream::pair()?;
    let (mut tx, driver) = viewer::channel(crate::test_pane(1));
    driver.pane.pending.lock().unwrap().writer = Some(Writer {
        stream: Box::new(client),
        generation: 1,
    });
    driver.inputs.start(Arc::clone(&driver.pane));
    tx.screen_ready(1).unwrap();

    let order = Arc::<Order>::default();
    let turn = Arc::new(order.command().expect("an idle order"));
    let fence = QueuedInput::new(1, 1, turn).expect("the generation is active");
    tx.queue.try_send(Message::Fence(fence)).unwrap();

    assert_eq!(frame::read_frame(&mut host)?, (INPUT_FENCE, vec![]));
    drop(driver.pane.fence.lock().unwrap().take());
    assert_eq!(frame::read_frame(&mut host)?, (b'x', vec![]));
    assert_eq!(driver.pane.generation.load(Ordering::Acquire), 0);
    Ok(())
}

fn grid(columns: u16) -> Geometry {
    GridSize { columns, rows: 40 }.try_into().unwrap()
}

#[test]
fn a_retired_writer_rejects_every_input() {
    use super::{Pane, Writer};

    let pane = Pane::new(crate::test_pane(1));
    pane.generation.store(2, Ordering::Release);
    for generation in [1, 2] {
        let mut writer = Writer {
            stream: Box::new(io::sink()),
            generation,
        };
        for input in [Input::UserBytes(vec![b'x']), Input::Focus] {
            assert_eq!(writer.send(&pane, input).is_ok(), generation == 2);
        }
    }
}

#[test]
fn lean_viewport_traces() {
    for line in include_str!("../../../../tests/fixtures/viewport.tsv").lines() {
        let fields: [&str; 7] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let [steps, wakes, writer, size, progress, ack, request] = fields;
        let key = [33; 16];
        let mut view = Viewport::default();
        let mut actual = String::new();

        for (generation, trace) in (1..).zip(steps.split('/')) {
            for change in trace.bytes() {
                let change = match change {
                    b'a' => Change::Resize(grid(80)),
                    b'b' => Change::Resize(grid(180)),
                    b'g' => Change::Applied,
                    b'p' => Change::Progress(0),
                    b'q' => Change::Progress(16),
                    b'r' => Change::Request(key),
                    _ => panic!("invalid trace {line}"),
                };
                actual.push(if view.update(generation, change) {
                    '+'
                } else {
                    '-'
                });
            }
        }

        assert_eq!(actual, wakes, "{line}");

        let mut sent = view.deliver(writer.parse().unwrap());
        if size != "0" {
            let expected = grid(size.parse().expect("trace column count"));
            assert!(
                matches!(sent.next(), Some(Input::Fit(grid)) if grid == expected),
                "{line}"
            );
        }

        if progress != "-" {
            let expected: u64 = progress.parse().expect("trace output count");
            assert!(
                matches!(sent.next(), Some(Input::Progress(n)) if n == expected),
                "{line}"
            );
        }

        if ack == "1" {
            assert!(
                matches!(sent.next(), Some(Input::SnapshotApplied)),
                "{line}"
            );
        }

        if request == "1" {
            assert!(
                matches!(sent.next(), Some(Input::ClaimControl(Claim::Request, k)) if k == key),
                "{line}"
            );
        }

        assert!(sent.next().is_none(), "{line}");
    }
}
