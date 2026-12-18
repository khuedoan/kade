mod admission;
mod attachment;
mod benchmark;
mod replies;
mod rig;
mod timeline;

use super::{ATTACHMENT_LIMIT, OUTPUT_QUEUE, Output, Request};
use kade_client::terminal::QueuedInput;
use kade_protocol::frame::{self, HEADER_LEN};
use kade_protocol::terminal::{
    AttachMode, Claim, GridSize, Input, PaneControlStatus, PaneController,
};
use rig::Host;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[test]
fn withdrawing_the_last_waiter_restores_only_automatic_focus() {
    for explicit in [false, true] {
        for disconnect in [false, true] {
            let mut host = Host::new(1);
            let owner = host.attach(AttachMode::Watch);
            let waiter = host.attach(AttachMode::Watch);
            let other = host.attach(AttachMode::Watch);

            host.send(
                owner.id,
                if explicit {
                    Input::ClaimControl(Claim::Take, [1; 16])
                } else {
                    Input::Focus
                },
            );
            host.send(waiter.id, Input::ClaimControl(Claim::Request, [2; 16]));
            host.send(other.id, Input::Focus);
            assert_eq!(host.status().waiting, [waiter.id]);

            if disconnect {
                host.step(Request::Detach(waiter.id));
            } else {
                host.send(waiter.id, Input::ClaimControl(Claim::Release, [2; 16]));
            }

            host.send(other.id, Input::Focus);
            host.send(other.id, Input::Bytes(b"other".to_vec()));
            host.send(owner.id, Input::Bytes(b"owner".to_vec()));

            assert_eq!(
                host.writes.try_recv().unwrap(),
                if explicit { b"owner" } else { b"other" }
            );
        }
    }
}

#[test]
fn a_delayed_claim_cannot_replace_a_disconnected_newer_stream() {
    for release in [true, false] {
        let mut host = Host::new(1);
        let old = host.attach(AttachMode::Watch);
        let new = host.attach(AttachMode::Watch);
        let next = host.attach(AttachMode::Watch);

        host.send(new.id, Input::ClaimControl(Claim::Take, [1; 16]));
        if release {
            host.send(next.id, Input::ClaimControl(Claim::Request, [2; 16]));
            host.send(new.id, Input::ClaimControl(Claim::Release, [1; 16]));
        }

        host.step(Request::Detach(new.id));
        if !release {
            host.send(next.id, Input::ClaimControl(Claim::Take, [2; 16]));
        }

        host.send(old.id, Input::ClaimControl(Claim::Take, [1; 16]));
        host.send(old.id, Input::Bytes(b"stale".to_vec()));
        host.send(next.id, Input::Bytes(b"next".to_vec()));

        assert_eq!(
            host.writes.try_recv().unwrap(),
            b"next",
            "release={release}"
        );

        let fresh = host.attach(AttachMode::Watch);
        host.send(fresh.id, Input::ClaimControl(Claim::Request, [1; 16]));
        assert_eq!(host.status().waiting, [fresh.id]);
    }

    for claim in [Claim::Request, Claim::Take, Claim::Release] {
        let mut host = Host::new(1);
        let old = host.attach(AttachMode::Watch);
        let new = host.attach(AttachMode::Watch);
        let next = host.attach(AttachMode::Watch);

        host.send(new.id, Input::ClaimControl(Claim::Take, [1; 16]));
        host.send(next.id, Input::ClaimControl(Claim::Request, [2; 16]));
        host.step(Request::Detach(new.id));

        let delayed = host.attach(AttachMode::Watch);
        let replacement = host.attach(AttachMode::Watch);
        host.send(replacement.id, Input::ClaimControl(Claim::Request, [1; 16]));
        host.step(Request::Detach(replacement.id));

        host.send(delayed.id, Input::ClaimControl(claim, [1; 16]));
        host.send(delayed.id, Input::UserBytes(b"delayed".to_vec()));
        host.send(old.id, Input::ClaimControl(claim, [1; 16]));
        host.send(old.id, Input::UserBytes(b"stale".to_vec()));
        host.send(next.id, Input::Bytes(b"next".to_vec()));

        assert_eq!(host.writes.try_recv().unwrap(), b"next");

        let latest = host.attach(AttachMode::Watch);
        host.send(latest.id, Input::ClaimControl(Claim::Request, [1; 16]));
        host.send(latest.id, Input::Bytes(b"latest".to_vec()));
        assert_eq!(host.writes.try_recv().unwrap(), b"latest");
    }
}

#[test]
fn identity_churn_cannot_revive_a_stale_stream() {
    let mut host = Host::new(1);
    let old = host.attach(AttachMode::Watch);

    for key in 1..=u8::try_from(ATTACHMENT_LIMIT + 1).unwrap() {
        let link = host.attach(AttachMode::Watch);
        host.send(link.id, Input::ClaimControl(Claim::Release, [key; 16]));
        host.step(Request::Detach(link.id));
    }

    host.send(old.id, Input::ClaimControl(Claim::Take, [1; 16]));
    host.send(old.id, Input::Bytes(b"stale".to_vec()));
    host.assert_no_write();

    let fresh = host.attach(AttachMode::Watch);
    host.send(fresh.id, Input::ClaimControl(Claim::Take, [1; 16]));
    host.send(fresh.id, Input::Bytes(b"fresh".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"fresh");
}

#[test]
fn a_returning_waiter_can_focus_then_claim_without_reviving_an_old_stream() {
    let mut host = Host::new(1);
    let auto = host.attach(AttachMode::Watch);
    let first = host.attach(AttachMode::Watch);

    host.send(auto.id, Input::Focus);
    host.send(first.id, Input::ClaimControl(Claim::Request, [1; 16]));
    host.step(Request::Detach(first.id));

    let delayed = host.attach(AttachMode::Watch);
    let current = host.attach(AttachMode::Watch);
    host.send(current.id, Input::Focus);
    host.send(auto.id, Input::ClaimControl(Claim::Request, [2; 16]));
    host.send(current.id, Input::ClaimControl(Claim::Request, [1; 16]));
    host.step(Request::Detach(current.id));

    host.send(delayed.id, Input::ClaimControl(Claim::Request, [1; 16]));
    host.send(delayed.id, Input::Bytes(b"stale".to_vec()));
    host.send(auto.id, Input::Bytes(b"next".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"next");
}

#[test]
fn a_disconnected_waiter_keeps_its_rank_but_cannot_delay_handoff() {
    for reconnect in [true, false] {
        let mut host = Host::new(1);
        let owner = host.attach(AttachMode::Watch);
        let first = host.attach(AttachMode::Watch);
        let second = host.attach(AttachMode::Watch);

        host.send(owner.id, Input::ClaimControl(Claim::Take, [1; 16]));
        host.send(first.id, Input::ClaimControl(Claim::Request, [2; 16]));
        host.send(second.id, Input::ClaimControl(Claim::Request, [3; 16]));
        host.step(Request::Detach(first.id));

        let replacement = host.attach(AttachMode::Watch);
        if reconnect {
            host.send(replacement.id, Input::ClaimControl(Claim::Request, [2; 16]));
            assert_eq!(host.status().waiting, [second.id, replacement.id]);
        }

        host.send(owner.id, Input::ClaimControl(Claim::Release, [1; 16]));
        host.send(second.id, Input::Bytes(b"second".to_vec()));
        assert_eq!(host.writes.try_recv().unwrap(), b"second");

        host.send(second.id, Input::ClaimControl(Claim::Release, [3; 16]));
        if !reconnect {
            assert_eq!(host.status().controller, None);
        }
    }
}

#[test]
fn request_retries_keep_the_waiters_place() {
    let mut host = Host::new(1);
    let clients = [1, 2, 3].map(|i| {
        let link = host.attach(AttachMode::Watch);
        host.send(link.id, Input::ClaimControl(Claim::Request, [i; 16]));
        link
    });

    let before = host.status();
    host.send(clients[1].id, Input::ClaimControl(Claim::Request, [2; 16]));
    assert_eq!(host.status(), before);
}

#[test]
fn replacement_arrives_before_the_previous_stream_closes() {
    let mut host = Host::new(1);
    let old = host.attach(AttachMode::Watch);
    host.send(old.id, Input::ClaimControl(Claim::Take, [1; 16]));

    let new = host.attach(AttachMode::Watch);
    host.send(new.id, Input::ClaimControl(Claim::Request, [1; 16]));
    let other = host.attach(AttachMode::Watch);
    host.send(other.id, Input::ClaimControl(Claim::Request, [2; 16]));

    host.step(Request::Detach(old.id));
    assert_eq!(
        host.status().controller,
        Some(PaneController::Explicit { attachment: new.id })
    );

    host.send(old.id, Input::UserBytes(b"old".to_vec()));
    host.send(new.id, Input::UserBytes(b"new".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"new");
}

#[test]
fn lean_session_traces() {
    let mut cases = include_str!("../../../tests/fixtures/session.tsv").split("start\n");

    for line in cases.next().unwrap().lines() {
        let [kind, queued, active, accepted]: [&str; 4] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(kind, "input");

        let issued = queued.parse().unwrap();
        let delivered = QueuedInput::new(issued, issued, Input::Focus)
            .and_then(|input| input.deliver(active.parse().unwrap()));

        assert_eq!(
            delivered.is_some(),
            accepted.parse::<bool>().unwrap(),
            "{line}"
        );
    }

    for trace in cases {
        let mut host = Host::new(1);
        let mut links: [Option<rig::Link>; 4] = Default::default();

        for line in trace.lines() {
            let [client, action, owner, waiting]: [&str; 4] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let client: u8 = client.parse().unwrap();
            let c = usize::from(client);

            if action == "drop" {
                host.step(Request::Detach(links[c].take().unwrap().id));
            } else {
                let old = if action == "reconnect" {
                    links[c].take()
                } else {
                    None
                };
                let link = links[c].get_or_insert_with(|| host.attach(AttachMode::Watch));

                let key = [client + 1; 16];
                let input = match action {
                    "focus" => Input::Focus,
                    "take" => Input::ClaimControl(Claim::Take, key),
                    "request" | "reconnect" => Input::ClaimControl(Claim::Request, key),
                    "release" => Input::ClaimControl(Claim::Release, key),
                    _ => panic!("{action}"),
                };
                host.send(link.id, input);

                if let Some(old) = old {
                    host.step(Request::Detach(old.id));
                }
            }

            let id = |n: &str| links[n.parse::<usize>().unwrap()].as_ref().unwrap().id;
            let controller = if owner == "-" {
                None
            } else {
                let attachment = id(&owner[1..]);
                Some(match &owner[..1] {
                    "e" => PaneController::Explicit { attachment },
                    "a" => PaneController::Automatic { attachment },
                    _ => panic!("{owner}"),
                })
            };
            let waiting = waiting.split(',').filter(|&n| n != "-").map(id).collect();

            assert_eq!(
                host.status(),
                PaneControlStatus {
                    controller,
                    waiting
                },
                "{line}\n{trace}"
            );

            for (byte, link) in (0_u8..).zip(&links) {
                let Some(link) = link else { continue };

                host.send(link.id, Input::Bytes(vec![byte]));
                let allowed = owner
                    .strip_prefix(['e', 'a'])
                    .is_some_and(|n| id(n) == link.id);

                assert_eq!(
                    host.writes.try_recv().ok(),
                    allowed.then_some(vec![byte]),
                    "{line}"
                );
            }
        }
    }
}

#[test]
fn interrupted_snapshot_restarts_and_partial_replay_resumes_once() {
    use kade_protocol::terminal::{Decoder, Event, FocusMode, RESUMED};
    use kade_terminal::Emulator;

    let mut host = Host::new(1);
    let mut decoder = Decoder::default();
    let mut screen = Emulator::try_new().unwrap();

    host.step(Request::Output(Output::Display(b"one".as_slice().into())));
    let mut first = host.attach(AttachMode::Watch);
    let cut = first.initial.len() - 1;
    for event in first.receive(&mut decoder, cut) {
        screen.apply(event).unwrap();
    }

    assert!(decoder.position().is_none());
    assert_eq!(
        rig::reconnect(&decoder),
        super::ViewStart::Screen {
            mode: FocusMode::Watch,
            position: None
        }
    );
    host.step(Request::Detach(first.id));

    let mut fresh = host.reconnect(&decoder);
    for event in fresh.receive(&mut decoder, usize::MAX) {
        screen.apply(event).unwrap();
    }
    host.step(Request::Detach(fresh.id));

    let cursor = decoder.position().unwrap();
    assert_eq!(
        rig::reconnect(&decoder),
        super::ViewStart::Screen {
            mode: FocusMode::Watch,
            position: Some(cursor)
        }
    );

    host.step(Request::Output(Output::Display(b"two".as_slice().into())));
    host.step(Request::Output(Output::Display(b"three".as_slice().into())));
    let mut replay = host.reconnect(&decoder);
    let mut wire = replay.initial.as_slice();
    assert_eq!(frame::read_frame(&mut wire).unwrap().0, RESUMED);
    assert_eq!(frame::read_frame(&mut wire).unwrap().1, b"two");

    let cut = replay.initial.len() - wire.len() + HEADER_LEN + 1;
    for event in replay.receive(&mut decoder, cut) {
        screen.apply(event).unwrap();
    }

    assert_eq!(
        decoder.position().unwrap().0.revision(),
        cursor.0.revision() + 1
    );
    host.step(Request::Detach(replay.id));

    let mut last = host.reconnect(&decoder);
    for event in last.receive(&mut decoder, usize::MAX) {
        screen.apply(event).unwrap();
    }

    assert_eq!(screen.screen().unwrap().grid_text().trim(), "onetwothree");

    host.step(Request::Detach(last.id));

    for _ in 0..257 {
        host.step(Request::Output(Output::Display(b"x".as_slice().into())));
    }

    let mut expired = host.reconnect(&decoder);
    let events = expired.receive(&mut decoder, usize::MAX);
    assert!(matches!(events.first(), Some(Event::Reset)));

    for event in events {
        screen.apply(event).unwrap();
    }

    assert_eq!(
        screen.screen().unwrap().grid_text().replace('\n', ""),
        format!("onetwothree{}", "x".repeat(257))
    );
}

#[test]
fn a_size_owner_cannot_type_and_a_departed_waiter_cannot_inherit_the_grid() {
    let mut host = Host::new(1);
    let keyboard = host.attach(AttachMode::Watch);
    let display = host.attach(AttachMode::Watch);
    let waiter = host.attach(AttachMode::Watch);
    for id in [keyboard.id, display.id, waiter.id] {
        host.send(id, Input::SnapshotApplied);
    }
    host.send(keyboard.id, Input::ClaimControl(Claim::Take, [1; 16]));
    host.send(
        keyboard.id,
        Input::Fit(GridSize::INITIAL.try_into().unwrap()),
    );
    let wide = GridSize {
        columns: 120,
        rows: 30,
    };
    host.send(display.id, Input::Resize(wide.try_into().unwrap()));
    host.send(display.id, Input::ClaimSize(Claim::Take));
    host.send(waiter.id, Input::ClaimSize(Claim::Request));
    host.send(display.id, Input::UserBytes(b"forbidden".to_vec()));
    host.assert_no_write();
    assert_eq!(GridSize::from(host.pane.block.grid), wide);
    host.step(Request::Detach(waiter.id));
    host.step(Request::Detach(display.id));
    assert_eq!(GridSize::from(host.pane.block.grid), GridSize::INITIAL);
    assert_eq!(host.pane.sizing.holder(), Some(keyboard.id));
    assert_eq!(host.pane.sizing.entries().len(), 1);
}

#[test]
fn an_unfocused_split_can_fit_an_unowned_pty_without_taking_input() {
    let narrow = GridSize {
        columns: 58,
        rows: 46,
    };
    let expanded = GridSize {
        columns: 82,
        rows: 46,
    };
    let other_grid = GridSize {
        columns: 96,
        rows: 32,
    };

    let mut host = Host::new(1);
    let left = host.attach(AttachMode::Watch);
    host.send(left.id, Input::Fit(narrow.try_into().unwrap()));
    assert_eq!(GridSize::from(host.pane.block.grid), GridSize::INITIAL);

    host.send(left.id, Input::SnapshotApplied);
    assert_eq!(GridSize::from(host.pane.block.grid), narrow);

    host.send(left.id, Input::Fit(expanded.try_into().unwrap()));
    assert_eq!(GridSize::from(host.pane.block.grid), expanded);
    assert_eq!(host.status().controller, None);

    host.send(left.id, Input::Bytes(b"ignored".to_vec()));
    host.assert_no_write();

    let other = host.attach(AttachMode::Watch);
    host.send(other.id, Input::SnapshotApplied);
    host.send(other.id, Input::Fit(other_grid.try_into().unwrap()));
    assert_eq!(GridSize::from(host.pane.block.grid), expanded);

    host.step(Request::Detach(left.id));
    assert_eq!(GridSize::from(host.pane.block.grid), other_grid);
    assert_eq!(host.status().controller, None);
}

#[test]
fn an_unowned_pty_keeps_the_first_ready_grid_until_that_view_leaves_or_releases() {
    let late_grid = GridSize {
        columns: 96,
        rows: 32,
    };
    let ready_grid = GridSize {
        columns: 82,
        rows: 46,
    };

    let mut host = Host::new(1);
    let late = host.attach(AttachMode::Watch);
    let ready = host.attach(AttachMode::Watch);

    host.send(late.id, Input::Fit(late_grid.try_into().unwrap()));
    host.send(ready.id, Input::SnapshotApplied);
    host.send(ready.id, Input::Fit(ready_grid.try_into().unwrap()));
    assert_eq!(GridSize::from(host.pane.block.grid), ready_grid);

    host.send(late.id, Input::SnapshotApplied);
    assert_eq!(GridSize::from(host.pane.block.grid), ready_grid);

    host.send(ready.id, Input::ClaimControl(Claim::Release, [1; 16]));
    assert_eq!(GridSize::from(host.pane.block.grid), late_grid);

    host.send(
        ready.id,
        Input::Fit(
            GridSize {
                columns: 84,
                rows: 48,
            }
            .try_into()
            .unwrap(),
        ),
    );
    assert_eq!(GridSize::from(host.pane.block.grid), late_grid);
    assert_eq!(host.status().controller, None);
}

#[test]
fn a_watching_split_cannot_resize_another_clients_terminal() {
    let owner_grid = GridSize {
        columns: 112,
        rows: 41,
    };
    let viewer_grid = GridSize {
        columns: 72,
        rows: 22,
    };

    for explicit in [false, true] {
        let mut host = Host::new(1);
        let viewer = host.attach(AttachMode::Watch);
        host.send(viewer.id, Input::SnapshotApplied);
        host.send(
            viewer.id,
            Input::Fit(
                GridSize {
                    columns: 96,
                    rows: 32,
                }
                .try_into()
                .unwrap(),
            ),
        );

        let owner = host.attach(AttachMode::Watch);
        let focus = if explicit {
            Input::ClaimControl(Claim::Take, [1; 16])
        } else {
            Input::Focus
        };
        host.send(owner.id, focus);
        host.send(owner.id, Input::SnapshotApplied);
        host.send(owner.id, Input::Fit(owner_grid.try_into().unwrap()));

        host.send(viewer.id, Input::Fit(viewer_grid.try_into().unwrap()));
        assert_eq!(GridSize::from(host.pane.block.grid), owner_grid);

        host.step(Request::Detach(owner.id));
        assert_eq!(GridSize::from(host.pane.block.grid), viewer_grid);
        assert_eq!(host.status().controller, None);
    }
}

#[test]
fn a_blocked_paste_cannot_cross_a_handoff_or_block_another_pane() {
    let first_grid = GridSize {
        columns: 120,
        rows: 40,
    };
    let next_grid = GridSize {
        columns: 96,
        rows: 32,
    };

    let mut host = Host::new(1);
    let mut other = Host::new(2);
    let first = host.attach(AttachMode::Watch);
    let next = host.attach(AttachMode::Watch);
    let separate = other.attach(AttachMode::Watch);

    host.send(first.id, Input::ClaimControl(Claim::Take, [1; 16]));
    host.send(first.id, Input::Fit(first_grid.try_into().unwrap()));
    assert_eq!(GridSize::from(host.pane.block.grid), GridSize::INITIAL);
    host.send(first.id, Input::SnapshotApplied);
    assert_eq!(GridSize::from(host.pane.block.grid), first_grid);

    host.send(next.id, Input::Fit(next_grid.try_into().unwrap()));
    host.send(next.id, Input::SnapshotApplied);
    assert_eq!(GridSize::from(host.pane.block.grid), first_grid);

    let accepted = host.input_bytes(first.id, b'i', b"accepted".to_vec());
    assert_eq!(accepted.try_recv(), Ok(()));
    let stalled = host.input_bytes(first.id, b'i', b"stalled".to_vec());
    assert_eq!(stalled.try_recv(), Err(mpsc::TryRecvError::Empty));

    other.send(separate.id, Input::UserBytes(b"independent".to_vec()));
    assert_eq!(other.writes.try_recv().unwrap(), b"independent");

    host.send(next.id, Input::ClaimControl(Claim::Take, [2; 16]));
    assert_eq!(stalled.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert!(first.output.is_disconnected());
    assert_eq!(GridSize::from(host.pane.block.grid), next_grid);
    assert_eq!(host.writes.try_recv().unwrap(), b"accepted");

    host.step(Request::Wake);
    host.send(next.id, Input::Bytes(b"new".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"new");
    host.assert_no_write();
}

#[test]
fn a_live_stream_cannot_move_a_different_clients_claim() {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Watch);
    let waiter = host.attach(AttachMode::Watch);

    host.send(owner.id, Input::ClaimControl(Claim::Take, [1; 16]));
    host.send(waiter.id, Input::ClaimControl(Claim::Request, [2; 16]));
    let before = host.status();

    for claim in [Claim::Request, Claim::Take, Claim::Release] {
        host.send(waiter.id, Input::ClaimControl(claim, [1; 16]));
        assert_eq!(host.status(), before);
    }
}

#[test]
fn an_old_stream_cannot_reclaim_a_newer_attachment() {
    let mut host = Host::new(1);
    let old = host.attach(AttachMode::Watch);
    let new = host.attach(AttachMode::Watch);

    host.send(new.id, Input::ClaimControl(Claim::Take, [1; 16]));
    host.send(old.id, Input::ClaimControl(Claim::Request, [1; 16]));
    host.send(old.id, Input::UserBytes(b"late".to_vec()));

    host.assert_no_write();
    assert_eq!(
        host.status().controller,
        Some(PaneController::Explicit { attachment: new.id })
    );
}

#[test]
fn a_stalled_watcher_can_recover_without_stalling_the_owner() {
    use kade_protocol::terminal::{Decoder, Event};

    let mut host = Host::new(1);
    let mut owner = host.attach(AttachMode::Watch);
    let mut watcher = host.attach(AttachMode::Watch);
    host.send(owner.id, Input::ClaimControl(Claim::Take, [1; 16]));

    let mut live = Decoder::default();
    let mut paused = Decoder::default();
    owner.receive(&mut live, usize::MAX);
    watcher.receive(&mut paused, usize::MAX);

    for _ in 0..=OUTPUT_QUEUE {
        host.step(Request::Output(Output::Display(b"x".as_slice().into())));
        let events = owner.receive(&mut live, usize::MAX);
        assert!(matches!(events.as_slice(), [Event::Output(bytes)] if bytes == b"x"));
    }

    assert!(watcher.output.is_disconnected());

    let mut resumed = host.reconnect(&paused);
    let events = resumed.receive(&mut paused, usize::MAX);
    assert!(matches!(events.first(), Some(Event::Resumed)));
    assert_eq!(paused.position(), live.position());

    host.send(owner.id, Input::UserBytes(b"live".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"live");
}

#[test]
fn closing_a_stalled_viewer_does_not_delay_the_next_socket_writer() {
    let mut host = Host::new(1);
    let first = host.attach(AttachMode::Watch);
    let second = host.attach(AttachMode::Watch);

    let (blocked, drained) = mpsc::channel();
    let mut viewers = host.pane.block.viewers;
    assert_eq!(viewers[0].id, first.id);
    viewers[0].drained = drained;

    let closing = thread::spawn(move || super::attachment::drain(viewers, Duration::from_secs(60)));

    for viewer in [first, second] {
        assert!(
            matches!(
                viewer.output.recv_timeout(Duration::from_secs(2)),
                Err(flume::RecvTimeoutError::Disconnected)
            ),
            "the queue for viewer {} stayed open",
            viewer.id
        );
    }

    assert!(!closing.is_finished());
    drop(blocked);
    closing.join().unwrap();
}

#[test]
fn lean_live_stream() {
    use kade_protocol::terminal::{Decoder, Event};
    use kade_terminal::Emulator;

    let traces = include_str!("../../../tests/fixtures/live-stream.tsv");
    assert_eq!(traces.lines().count(), 108);
    for trace in traces.lines() {
        let [events, cut, snapshot, pending]: [&str; 4] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let (before, after) = events.split_at(cut.parse().unwrap());
        let mut host = Host::new(1);
        let owner = host.attach(AttachMode::Active);
        host.send(owner.id, Input::SnapshotApplied);
        let record = |host: &mut Host, changes: &str| {
            for byte in changes.bytes() {
                if byte == b'R' {
                    let mut grid = GridSize::from(host.pane.block.grid);
                    grid.columns += 1;
                    host.send(owner.id, Input::Fit(grid.try_into().unwrap()));
                } else {
                    host.step(Request::Output(Output::Display([byte].into())));
                }
            }
        };
        record(&mut host, before);
        let mut viewer = host.attach(AttachMode::Watch);
        record(&mut host, after);

        let mut decoder = Decoder::default();
        let mut screen = Emulator::try_new().unwrap();
        let mut restored = false;
        let mut live = String::from("-");
        for event in viewer.receive(&mut decoder, usize::MAX) {
            match &event {
                Event::Output(bytes) => live.push_str(str::from_utf8(bytes).unwrap()),
                Event::Resized(_) => live.push('R'),
                _ => {}
            }
            let update = screen.apply(event).unwrap();
            if matches!(update, kade_terminal::Update::Ready) {
                assert!(!restored, "{trace}");
                restored = true;
                assert_eq!(
                    screen.screen().unwrap().grid_text().trim(),
                    snapshot[1..].replace('R', ""),
                    "{trace}"
                );
                assert_eq!(
                    usize::from(screen.dimensions().columns - GridSize::INITIAL.columns),
                    snapshot.matches('R').count(),
                    "{trace}"
                );
            }
        }
        assert!(restored, "{trace}");
        assert_eq!(live, pending, "{trace}");
        assert_eq!(
            screen.screen().unwrap().grid_text().trim(),
            events.replace('R', ""),
            "{trace}"
        );
        assert_eq!(
            screen.dimensions(),
            GridSize::from(host.pane.block.grid),
            "{trace}"
        );
    }
}
