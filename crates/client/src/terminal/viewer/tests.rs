use super::{Event, channel};
use crate::Stream;
use crate::host::order::Order;
use crate::host::{Host, Registration};
use crate::terminal::Attachment;
use kade_protocol::frame;
use kade_protocol::terminal::{Address, CURSOR, Input, PendingAttachment, Position};
use std::cell::Cell;
use std::io::{self, Cursor};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

fn opening() -> Registration {
    let mut frames = Vec::new();
    frame::write_frame(&mut frames, b'x', &[]).unwrap();
    let process = Address::decode(&[1; 48]).unwrap();
    let record = (CURSOR, Position::new([7; 16], 0).encode().to_vec());
    Registration::Started(Attachment {
        link: Stream::new(Cursor::new(frames), io::sink()),
        pending: PendingAttachment {
            process,
            first: record,
        },
    })
}

#[test]
fn a_closed_receiver_gets_no_further_callbacks() {
    let (input, driver) = channel(crate::test_pane(1));
    let seen = Cell::new(0);
    driver.registered(
        &Host::local("test".into(), || unreachable!()),
        "main",
        opening(),
        |_| {
            seen.set(seen.get() + 1);
            false
        },
    );
    assert_eq!(seen.get(), 1);
    assert!(input.viewer().active_pane().is_none());
}

#[test]
fn closing_before_the_first_screen_releases_later_commands() {
    let (mut input, driver) = channel(crate::test_pane(1));
    let order = Arc::new(Order::default());
    input.order_with(Arc::clone(&order));
    input.try_send(Input::UserBytes(vec![b'a'])).unwrap();
    let next = order.command().unwrap();
    driver.registered(
        &Host::local("test".into(), || unreachable!()),
        "main",
        opening(),
        |event| {
            assert!(matches!(event, Event::Terminal { .. } | Event::Exited));
            true
        },
    );

    let (send, done) = mpsc::channel();
    thread::spawn(move || {
        next.wait();
        let _closed = send.send(());
    });
    done.recv_timeout(Duration::from_secs(3))
        .expect("a pending key held the host order");
    assert!(input.pending_input(), "unwritten key was acknowledged");
}
