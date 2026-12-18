mod rig;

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
