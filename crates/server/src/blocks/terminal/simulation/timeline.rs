use super::super::{Output, Request};
use super::rig::{Host, Link};
use kade_client::terminal::QueuedInput;
use kade_protocol::terminal::{
    AttachMode, Claim, Decoder, Input, PaneControlStatus, PaneController,
};
use kade_terminal::Emulator;
use proptest::prelude::*;
use proptest::test_runner::{RngSeed, TestError, TestRunner};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::{env, fs};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Action {
    Take,
    Request,
    Release,
    Type,
    Cut,
    Reconnect,
    Output,
    Receive,
    Restart,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Step {
    advance: u8,
    delay: u8,
    pane: usize,
    client: usize,
    action: Action,
}

#[derive(Serialize, Deserialize)]
struct Trace {
    seed: u64,
    steps: Vec<Step>,
}

fn step() -> impl Strategy<Value = Step> {
    use Action::*;

    let action = prop_oneof![
        2 => Just(Take),
        3 => Just(Request),
        2 => Just(Release),
        5 => Just(Type),
        3 => Just(Cut),
        3 => Just(Reconnect),
        5 => Just(Output),
        3 => Just(Receive),
        1 => Just(Restart),
    ];

    (0..5u8, 0..15u8, 0..2usize, 0..4usize, action).prop_map(
        |(advance, delay, pane, client, action)| Step {
            advance,
            delay,
            pane,
            client,
            action,
        },
    )
}

#[derive(Default)]
struct Client {
    link: Option<Link>,
    decoder: Decoder,
    screen: Option<Emulator>,

    claimed: bool,
    generation: u64,
    last_write: u64,
}

impl Client {
    fn connect(&mut self, host: &mut Host, key: u8) {
        self.generation += 1;
        self.last_write = 0;

        let link = host.reconnect(&self.decoder);
        if self.claimed {
            host.send(link.id, Input::ClaimControl(Claim::Request, [key; 16]));
        }
        self.link = Some(link);
    }

    fn receive(&mut self, limit: usize) {
        let Some(link) = self.link.as_mut() else {
            return;
        };

        let screen = self
            .screen
            .get_or_insert_with(|| Emulator::try_new().unwrap());
        for event in link.receive(&mut self.decoder, limit) {
            screen.apply(event).unwrap();
        }
    }

    fn check_screen(&mut self, expected: &str) {
        self.receive(usize::MAX);
        let screen = self.screen.as_mut().unwrap().screen().unwrap();
        assert_eq!(screen.grid_text().replace('\n', ""), expected);
    }
}

struct Lane {
    host: Host,
    clients: [Client; 4],
    taken: BTreeSet<u64>,
    text: String,
    epoch: u8,
}

impl Lane {
    fn new(epoch: u8) -> Self {
        Self {
            host: Host::new(epoch),
            clients: Default::default(),
            taken: BTreeSet::new(),
            text: String::new(),
            epoch,
        }
    }

    fn check(&mut self) -> PaneControlStatus {
        let status = self.host.status();
        let live = |id| self.host.pane.block.viewers.iter().any(|v| v.id == id);
        let owner = status.controller.map(PaneController::attachment);

        assert!(owner.is_none_or(live));
        assert!(owner.is_some() || status.waiting.is_empty());

        for (i, id) in status.waiting.iter().enumerate() {
            assert!(live(*id) && Some(*id) != owner && !status.waiting[..i].contains(id));
        }

        status
    }

    fn deliver(&mut self, index: usize, generation: u64, input: QueuedInput) {
        let before = self.check();
        let client = &mut self.clients[index];
        let Some(link) = &client.link else { return };
        let Some(input) = input.deliver(client.generation) else {
            assert_ne!(generation, client.generation);
            return;
        };

        assert_eq!(
            generation, client.generation,
            "stale input crossed a reconnect"
        );

        let id = link.id;
        if let Input::ClaimControl(claim, _) = input {
            client.claimed = claim != Claim::Release;
            self.host.send(id, input);
            let after = self.check();

            match claim {
                Claim::Take => {
                    assert_eq!(
                        after.controller,
                        Some(PaneController::Explicit { attachment: id })
                    );

                    if let Some(PaneController::Explicit { attachment }) = before.controller
                        && attachment != id
                        && self.taken.contains(&attachment)
                    {
                        assert_eq!(
                            after.waiting.first(),
                            Some(&attachment),
                            "the most recently displaced taker must be next"
                        );
                    }

                    self.taken.insert(id);
                }
                Claim::Request if before.waiting.contains(&id) => assert_eq!(before, after),
                Claim::Request => {}
                Claim::Release => {
                    self.taken.remove(&id);
                    check_handoff(&before, &after, id);
                }
            }
        } else if let Input::UserBytes(bytes) = input {
            self.host.send(id, Input::UserBytes(bytes.clone()));
            let after = self.check();
            if matches!(before.controller, Some(PaneController::Explicit { .. })) {
                assert_eq!(before, after, "typing stole control");
            }

            let allowed = after.controller.map(PaneController::attachment) == Some(id);
            assert_eq!(self.host.writes.try_recv().ok(), allowed.then_some(bytes));
            self.host.assert_no_write();
        } else {
            unreachable!()
        }
    }
}

fn check_handoff(before: &PaneControlStatus, after: &PaneControlStatus, leaving: u64) {
    if before.controller.map(PaneController::attachment) == Some(leaving)
        && let Some(&attachment) = before.waiting.first()
    {
        assert_eq!(
            after.controller,
            Some(PaneController::Explicit { attachment })
        );
        assert_eq!(after.waiting, before.waiting[1..]);
    }
}

#[test]
fn every_mix_of_takes_and_requests_hands_off_in_rank_order() {
    for mask in 0..8 {
        let mut host = Host::new(1);
        let mut arrivals = Vec::new();
        for client in 0..4 {
            let link = host.attach(AttachMode::Watch);
            let take = client == 0 || mask & (1 << (client - 1)) != 0;
            let claim = if take { Claim::Take } else { Claim::Request };
            let key = [client + 1; 16];
            host.send(link.id, Input::ClaimControl(claim, key));
            arrivals.push((take, client, key, link));
        }

        arrivals.sort_by_key(|(take, client, ..)| Reverse((*take, *client)));

        for (index, (_, _, key, link)) in arrivals.iter().enumerate() {
            let waiting = arrivals[index + 1..]
                .iter()
                .map(|(_, _, _, link)| link.id)
                .collect();
            assert_eq!(
                host.status(),
                PaneControlStatus {
                    controller: Some(PaneController::Explicit {
                        attachment: link.id
                    }),
                    waiting
                }
            );

            host.send(link.id, Input::Bytes(b"active".to_vec()));
            assert_eq!(host.writes.try_recv().unwrap(), b"active");
            host.send(link.id, Input::ClaimControl(Claim::Release, *key));
        }
    }
}

enum Delivery {
    Send(u64, QueuedInput),
    Detach(u8, u64),
}

fn run(trace: &[Step]) {
    let mut lanes = [Lane::new(1), Lane::new(2)];
    let mut pending = BTreeMap::new();
    let mut now = 0u64;

    for (order, step) in trace.iter().enumerate() {
        now += u64::from(step.advance);
        while pending
            .first_key_value()
            .is_some_and(|(&(due, _), _)| due <= now)
        {
            let (_, (pane, client, event)) = pending.pop_first().unwrap();
            dispatch(&mut lanes[pane], client, event);
        }

        let lane = &mut lanes[step.pane];
        let client = &mut lane.clients[step.client];
        let key = u8::try_from(step.client + 1).unwrap();
        let due = now + u64::from(step.delay);
        let mut schedule = |at, event| {
            pending.insert((at, order), (step.pane, step.client, event));
        };

        match step.action {
            Action::Output => {
                let text = format!("{order:02x}");
                lane.text.push_str(&text);
                lane.host
                    .step(Request::Output(Output::Display(text.as_bytes().into())));
            }
            Action::Restart => {
                lane.epoch += 2;
                lane.host = Host::new(lane.epoch);
                lane.text.clear();
                lane.taken.clear();

                for client in &mut lane.clients {
                    client.link = None;
                }
            }
            Action::Cut | Action::Reconnect => {
                if let Some(link) = client.link.as_ref() {
                    schedule(due, Delivery::Detach(lane.epoch, link.id));
                    if matches!(step.action, Action::Cut) {
                        client.receive(usize::from(step.delay) * 17);
                    }
                    client.link = None;
                }

                if matches!(step.action, Action::Reconnect) {
                    client.connect(&mut lane.host, key);
                }
            }
            Action::Receive => {
                if client.link.is_none() {
                    client.connect(&mut lane.host, key);
                }
                client.check_screen(&lane.text);
            }
            action => {
                if client.link.is_none() {
                    client.connect(&mut lane.host, key);
                }

                let input = match action {
                    Action::Take => Input::ClaimControl(Claim::Take, [key; 16]),
                    Action::Request => Input::ClaimControl(Claim::Request, [key; 16]),
                    Action::Release => Input::ClaimControl(Claim::Release, [key; 16]),
                    Action::Type => {
                        Input::UserBytes(format!("{}:{key}:{order}", step.pane).into_bytes())
                    }
                    _ => unreachable!(),
                };

                client.last_write = client.last_write.max(due);
                let queued = QueuedInput::new(client.generation, client.generation, input).unwrap();
                schedule(client.last_write, Delivery::Send(client.generation, queued));
            }
        }

        lane.check();
    }

    for (_, (pane, client, event)) in pending {
        dispatch(&mut lanes[pane], client, event);
    }

    for lane in &mut lanes {
        for (key, client) in (1_u8..).zip(&mut lane.clients) {
            if client.link.is_none() {
                client.connect(&mut lane.host, key);
            }
            client.check_screen(&lane.text);
        }

        lane.check();
    }
}

fn dispatch(lane: &mut Lane, client: usize, event: Delivery) {
    match event {
        Delivery::Send(generation, input) => lane.deliver(client, generation, input),
        Delivery::Detach(epoch, id) if epoch == lane.epoch => {
            let before = lane.check();
            lane.host.step(Request::Detach(id));
            check_handoff(&before, &lane.check(), id);
        }
        Delivery::Detach(..) => {}
    }
}

#[test]
fn scheduled_sessions() {
    if let Some(path) = env::var_os("KADE_SIM_TRACE") {
        let trace: Trace = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        run(&trace.steps);
        return;
    }

    let mut config = ProptestConfig::default();
    let seed = match config.rng_seed {
        RngSeed::Fixed(seed) => seed,
        RngSeed::Random => 0x4b_41_44_45,
    };
    config.rng_seed = RngSeed::Fixed(seed);
    config.failure_persistence = None;

    let mut runner = TestRunner::new(config);
    let result = runner.run(&prop::collection::vec(step(), 1..97), |steps| {
        run(&steps);
        Ok(())
    });

    if let Err(TestError::Fail(reason, steps)) = result {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/session-failure.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            serde_json::to_vec_pretty(&Trace { seed, steps }).unwrap(),
        )
        .unwrap();

        panic!(
            "{reason}, seed {seed}, replay with just replay-session {}",
            path.display()
        );
    }

    result.unwrap();
}
