//! Exercise pane control while the socket reader runs ahead of the UI.

use super::{Attached, Snapshot};
use crate::session::{Event, InputSender, PaneEvent, tests};
use anyhow::Result;
use kade_client::terminal::InputError;
use kade_protocol::frame;
use kade_protocol::terminal::{self, Claim, Input};
use std::io::{ErrorKind, Read as _};
use std::iter;
use std::os::unix::net::UnixStream;

fn issue(input: &mut InputSender, steps: impl Iterator<Item = (u8, u8)>) {
    for (key, step) in steps {
        let claim = match step {
            b'r' => Claim::Request,
            b't' => Claim::Take,
            b'x' => Claim::Release,
            _ => panic!("unknown claim {step}"),
        };

        let sent = input.try_send(Input::ClaimControl(claim, [key; 16]));
        if claim == Claim::Take {
            assert!(matches!(sent, Err(InputError::Connecting)), "take at {key}");
        } else {
            assert!(sent.is_ok(), "claim {step} at {key}");
        }
    }
}

fn delayed_screen(
    snapshot: &Snapshot,
    link: &mut Attached,
    mut first: UnixStream,
) -> Result<(UnixStream, Event)> {
    snapshot.send(&mut first, b'k')?;
    snapshot.send(&mut first, b'r')?;
    let stale = tests::receive(&link.events)?;
    drop(first);

    assert!(matches!(
        tests::receive(&link.events)?,
        Event::Pane(_, PaneEvent::Reconnecting)
    ));

    let mut next = link.accept_watch()?;
    let cursor = tests::receive(&link.events)?;

    assert!(!link.apply(stale, &mut next)?);
    Ok((next, cursor))
}

fn requests(snapshot: &Snapshot, steps: &str, expected: u8, delay: Option<usize>) -> Result<()> {
    let (mut link, mut peer) = Attached::open()?;
    let mut claims = (1_u8..).zip(steps.bytes());
    let mark = || Input::Bytes(vec![1]);

    if let Some(offset) = delay {
        issue(&mut link.input, claims.by_ref().take(offset));
        let (next, cursor) = delayed_screen(snapshot, &mut link, peer)?;
        peer = next;
        issue(&mut link.input, claims);
        assert!(!link.input.interrupt());
        assert!(!link.apply(cursor, &mut peer)?);
    } else {
        issue(&mut link.input, claims);

        link.input.try_send(mark()).unwrap();
    }

    assert_eq!(link.input.wants_control(), expected != 0);

    snapshot.send(&mut peer, b'k')?;
    snapshot.send(&mut peer, b'r')?;
    assert!(link.next(&mut peer)?);
    if delay.is_some() {
        link.input.try_send(mark()).unwrap();
    }

    if expected != 0 {
        let (op, body) = frame::read_frame(&mut peer)?;
        assert_eq!(op, terminal::CONTROL_CLAIM);
        assert_eq!(Claim::decode(&body), Some((Claim::Request, [expected; 16])));
    }

    assert_eq!(frame::read_frame(&mut peer)?, (b'i', vec![1]));
    link.exit(peer)
}

#[test]
fn lean_control_requests() -> Result<()> {
    use anyhow::Context as _;

    let snapshot = Snapshot::try_new()?;

    for case in include_str!("../../../../tests/fixtures/control-requests.tsv").lines() {
        let (steps, key) = case.split_once('\t').unwrap();
        for delay in iter::once(None).chain((0..=steps.len()).map(Some)) {
            requests(&snapshot, steps, key.parse()?, delay)
                .with_context(|| format!("{case}, late screen at {delay:?}"))?;
        }
    }

    Ok(())
}

#[test]
fn control_after_reconnect_waits_for_the_displayed_screen() -> Result<()> {
    let (mut link, mut first) = Attached::open()?;
    let snapshot = Snapshot::try_new()?;
    snapshot.send(&mut first, b'k')?;
    snapshot.send(&mut first, b'r')?;
    assert!(link.next(&mut first)?);

    let key = [17; 16];
    link.input
        .try_send(Input::ClaimControl(Claim::Take, key))
        .unwrap();
    assert_eq!(
        Claim::decode(&frame::read_frame(&mut first)?.1),
        Some((Claim::Take, key))
    );

    assert!(!link.interrupt(first)?);
    let mut next = link.accept_watch()?;
    assert!(!link.next(&mut next)?);
    snapshot.send(&mut next, b'k')?;
    snapshot.send(&mut next, b'r')?;
    let screen = tests::receive(&link.events)?;

    next.set_nonblocking(true)?;
    assert!(
        matches!(next.read(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock),
        "the host granted control before the desktop could accept the first key"
    );
    next.set_nonblocking(false)?;

    assert!(link.apply(screen, &mut next)?);
    link.input
        .try_send(Input::UserBytes(b"restart\r".to_vec()))
        .unwrap();

    let (op, data) = frame::read_frame(&mut next)?;
    assert_eq!(op, terminal::CONTROL_CLAIM);
    assert_eq!(Claim::decode(&data), Some((Claim::Request, key)));
    assert_eq!(frame::read_frame(&mut next)?.0, b'f');
    assert_eq!(frame::read_frame(&mut next)?, (b'i', b"restart\r".to_vec()));

    link.exit(next)
}

#[test]
fn clipboard_intent_preserves_chunked_text() -> Result<()> {
    let snapshot = Snapshot::try_new()?;
    let (mut link, mut peer) = Attached::open()?;
    snapshot.send(&mut peer, b'k')?;
    snapshot.send(&mut peer, b'r')?;
    assert!(link.next(&mut peer)?);

    let text = "a\nb".repeat(frame::FRAME_LIMIT);
    let input = Input::clipboard(text.clone(), Some(false))?;
    link.input.try_send(input).unwrap();
    assert_eq!(frame::read_frame(&mut peer)?, (b'f', Vec::new()));
    let (op, body) = frame::read_frame(&mut peer)?;
    assert_eq!(op, terminal::INTENT);
    let bytes = frame::read_message(&mut peer, body)?;
    let terminal::Intent::Stage {
        number,
        text: original,
        bracketed: false,
    } = serde_json::from_slice::<terminal::ViewInput>(&bytes)?.intent
    else {
        panic!("missing staged paste");
    };
    assert_eq!(original, text);
    let (op, bytes) = frame::read_frame(&mut peer)?;
    assert_eq!(op, terminal::INTENT);
    assert!(
        matches!(serde_json::from_slice::<terminal::ViewInput>(&bytes)?.intent,terminal::Intent::Confirm(n) if n==number)
    );
    link.exit(peer)
}
