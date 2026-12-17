use super::{Delivery, Refusal, Registration, Request};
use anyhow::Result;
use kade_protocol::api::client::ClientAction;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn registration(tx: &async_channel::Sender<Delivery>) -> Registration {
    Registration {
        name: "desk".into(),
        target: Arc::new(Mutex::new(tx.clone())),
        events: None,
    }
}

#[test]
fn lean_queued_requests() -> Result<()> {
    for line in include_str!("../../tests/fixtures/client-control.tsv").lines() {
        let [steps, current, destination] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let (mut tx, rx) = async_channel::bounded(1);
        let mut windows = vec![(rx, Some(registration(&tx)))];
        let active = Arc::downgrade(&windows[0].1.as_ref().unwrap().target);
        let mut now = Instant::now();
        let submit = |deadline| {
            let request = ClientAction::Do {
                name: "window.new".into(),
            };
            Delivery::enqueue(&active, Request::Action(request), deadline)
        };

        let reply = submit(now + Duration::from_secs(2))?;
        submit(now).expect_err("A full window inbox must refuse another command");

        for step in steps.chars() {
            let owner = &mut windows.last_mut().unwrap().1;
            match step {
                'm' => {
                    let (next, rx) = async_channel::bounded(1);
                    tx = next;
                    let moved = owner.take();
                    if let Some(reg) = &moved {
                        reg.retarget(tx.clone());
                    }
                    windows.push((rx, moved));
                }
                '-' => *owner = None,
                '+' => *owner = Some(registration(&tx)),
                't' => now += Duration::from_secs(1),
                _ => panic!("Unknown step {step}"),
            }
        }

        let call = windows[0].0.try_recv()?;
        if let Some((_, ack)) = call.accept_at(windows[0].1.as_ref(), now) {
            ack.finish(Ok::<_, Refusal>(()));
        }
        assert_eq!(
            reply.try_recv()?.is_ok(),
            current.parse::<bool>()?,
            "{line}"
        );

        let follow_up = submit(now + Duration::from_secs(1));
        if destination == "-" {
            follow_up.expect_err("A disabled link cannot send another command");
        } else {
            let (inbox, owner) = &windows[destination.parse::<usize>()?];
            let call = inbox.try_recv()?;
            let (_, ack) = call
                .accept_at(owner.as_ref(), now)
                .expect("active registration");
            ack.finish(Ok::<_, Refusal>(()));
            follow_up?.try_recv()??;
        }

        assert!(windows.iter().all(|(rx, _)| rx.is_empty()), "{line}");
    }

    Ok(())
}
