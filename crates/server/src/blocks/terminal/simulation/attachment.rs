//! Replay the Lean attachment and connection schedules through the host and viewer.
use super::rig::{Host, Link};
use crate::blocks::terminal::{Frame, Output, Request};
use kade_client::Link as ServerLink;
use kade_client::terminal::{Replica, TerminalStream};
use kade_protocol::frame;
use kade_protocol::terminal::{
    Address, AttachMode, AttachRequest, Event, GridSize, Input, PendingAttachment,
};
use kade_session::{
    BlockId, BlockRegistry, BootId, NewTerminal, ProcessId, ProcessRef, SessionScope,
    TerminalBinding,
};
use kade_terminal::Emulator;
use std::collections::HashMap;
use std::num::NonZeroU128;

fn address(boot: &str, block: &str, process: &str) -> ProcessRef {
    ProcessRef {
        boot: BootId(boot.parse().unwrap()),
        block: BlockId(block.parse().unwrap()),
        process: ProcessId(process.parse().unwrap()),
    }
}

fn connect(request: ProcessRef, response: ProcessRef) -> bool {
    let mut blocks = BlockRegistry::<_, ()>::new(BootId(NonZeroU128::MIN));
    let main = TerminalBinding {
        name: "main".into(),
        process: address("1", "1", "1"),
    };
    blocks
        .insert_terminal(
            NewTerminal {
                binding: main,
                scope: SessionScope::Ungrouped,
                label: None,
                after: None,
            },
            (),
        )
        .unwrap();
    let encoded = AttachRequest::Open {
        address: Address::Bound(request),
        mode: AttachMode::Watch,
        name: "main",
    }
    .encode();
    let decoded = AttachRequest::decode(&encoded).unwrap();
    let expected = decoded.address();
    let owned = blocks.named(decoded.name()).unwrap().binding.process;
    let received = Address::decode(&Address::encode(response)).unwrap();
    expected.check(owned).is_ok() && expected.check(received).is_ok()
}

struct View {
    link: Link,
    stream: Option<TerminalStream<'static>>,
    screen: Emulator,
}

impl View {
    fn attach(host: &mut Host) -> Self {
        Self {
            link: host.attach(AttachMode::Watch),
            stream: None,
            screen: Emulator::try_new().unwrap(),
        }
    }

    fn restore(&mut self, expected: &str) {
        let mut wire = self.link.initial.as_slice();
        let (op, data) = frame::read_frame(&mut wire).unwrap();
        let (opening, mut stream) = Replica::new("main")
            .attach(PendingAttachment {
                process: Address::decode(&[1; 48]).unwrap(),
                first: (op, data),
            })
            .unwrap();
        self.screen.apply(opening).unwrap();
        while !wire.is_empty() {
            let (op, data) = frame::read_frame(&mut wire).unwrap();
            if let Some(event) = stream.receive(op, data).unwrap() {
                self.screen.apply(event).unwrap();
            }
        }
        self.stream = Some(stream);
        let text = self.screen.screen().unwrap().grid_text();
        assert_eq!(
            text.split_whitespace().collect::<String>(),
            expected.replace('R', "")
        );
        assert_eq!(
            usize::from(self.screen.dimensions().columns - GridSize::INITIAL.columns),
            expected.matches('R').count()
        );
    }

    fn poll(view: &mut Option<Self>) -> String {
        let Some(current) = view else {
            return "closed".into();
        };
        let frame = match current.link.output.try_recv() {
            Ok(frame) => frame,
            Err(flume::TryRecvError::Empty) => return "empty".into(),
            Err(flume::TryRecvError::Disconnected) => {
                *view = None;
                return "closed".into();
            }
        };
        let Some(Frame(op, bytes)) = current.link.delivery.admit(frame) else {
            *view = None;
            return "lagged".into();
        };
        let event = current
            .stream
            .as_mut()
            .expect("restore before polling")
            .receive(op, bytes.to_vec())
            .unwrap()
            .unwrap();
        let token = match &event {
            Event::Output(data) => str::from_utf8(data).unwrap().to_owned(),
            Event::Resized(_) => "R".into(),
            _ => panic!("unexpected stream record"),
        };
        current.screen.apply(event).unwrap();
        token
    }
}

fn index(value: &str) -> usize {
    value.parse().unwrap()
}

fn replay(trace: &str) {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    host.send(owner.id, Input::SnapshotApplied);
    let mut views: [Option<View>; 2] = [None, None];
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            [
                "connect",
                boot,
                block,
                process,
                host,
                resource,
                running,
                result,
            ] => assert_eq!(
                connect(
                    address(boot, block, process),
                    address(host, resource, running)
                ),
                *result == "true",
                "{line}"
            ),
            ["write", "R"] => {
                let mut size = GridSize::from(host.pane.block.grid);
                size.columns += 1;
                host.send(owner.id, Input::Fit(size.try_into().unwrap()));
            }
            ["write", text] => {
                host.step(Request::Output(Output::Display(text.as_bytes().into())));
            }
            ["attach", i] => {
                let slot = &mut views[index(i)];
                if let Some(old) = slot.take() {
                    host.step(Request::Detach(old.link.id));
                }
                *slot = Some(View::attach(&mut host));
            }
            ["drop", i] => host.step(Request::Detach(views[index(i)].take().unwrap().link.id)),
            ["restore", i, expected] => {
                let view = views[index(i)].as_mut().unwrap();
                view.restore(expected.strip_prefix('-').unwrap());
                host.send(view.link.id, Input::SnapshotApplied);
            }
            ["keyboard", i, expected] => {
                let view = views[index(i)].as_ref().unwrap();
                host.send(view.link.id, Input::UserBytes(b"key".to_vec()));
                let written = host.writes.try_recv().ok();
                assert_eq!(
                    written.as_deref(),
                    (*expected == "true").then_some(&b"key"[..]),
                    "{line}"
                );
            }
            ["poll", i, expected] => {
                assert_eq!(View::poll(&mut views[index(i)]), *expected, "{trace}");
            }
            _ => panic!("invalid attachment step {line}"),
        }
    }
}

fn probe_route(host: &mut Host, expected: &str) {
    host.send_command(b"cli").unwrap();
    assert_eq!(host.writes.try_recv().unwrap(), b"cli");
    let mut view = View::attach(host);
    view.restore(expected);
    host.send(view.link.id, Input::SnapshotApplied);
    host.send(view.link.id, Input::Focus);
    let mut size = GridSize::INITIAL;
    size.columns += 1;
    host.send(view.link.id, Input::Fit(size.try_into().unwrap()));
    let mut next = View::attach(host);
    next.restore(&format!("{expected}R"));
    host.send(next.link.id, Input::SnapshotApplied);
    host.send(next.link.id, Input::UserBytes(b"key".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"key");
    host.send(
        next.link.id,
        Input::Fit(GridSize::INITIAL.try_into().unwrap()),
    );
    host.step(Request::Detach(view.link.id));
    host.step(Request::Detach(next.link.id));
}

fn distributed(trace: &str) {
    let mut servers = [Host::new(1), Host::new(1)];
    for (server, byte) in servers.iter_mut().zip(*b"AB") {
        server.step(Request::Output(Output::Display([byte].into())));
    }
    let mut links = [ServerLink::default(), ServerLink::default()];
    let mut tickets = HashMap::new();
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["begin", s, g] => assert!(
                tickets
                    .insert((*s, *g), links[index(s)].connect())
                    .is_none()
            ),
            ["ready", s, g] => {
                links[index(s)].bootstrap(&tickets[&(*s, *g)], index(s));
            }
            ["lost", s, g] => {
                links[index(s)].disconnect(&tickets[&(*s, *g)]);
            }
            ["route", target, s, g, expected] => {
                let route = links[index(target)].get(&tickets[&(*s, *g)]);
                assert_eq!(route.is_some(), *expected != "-", "{line}");
                if let Some(&server) = route {
                    assert_eq!(server, index(target));
                    probe_route(&mut servers[server], expected);
                }
                for host in &servers {
                    host.assert_no_write();
                }
            }
            _ => panic!("invalid distributed step {line}"),
        }
    }
}

#[test]
fn drained_view_distinguishes_idle_from_closed() {
    let mut host = Host::new(1);
    let mut view = Some(View::attach(&mut host));
    view.as_mut().unwrap().restore("");
    assert_eq!(View::poll(&mut view), "empty");
    drop(host);
    assert_eq!(View::poll(&mut view), "closed");
    assert!(view.is_none());
}

#[test]
fn lean_attachment_replay() {
    let traces = include_str!("../../../../tests/fixtures/attachment-replay.txt")
        .strip_prefix("reset\n")
        .unwrap();
    let mut counts = (0, 0);
    for trace in traces.split("reset\n") {
        if let Some(steps) = trace.strip_prefix("distributed\n") {
            distributed(steps);
            counts.1 += 1;
        } else {
            replay(trace);
            counts.0 += 1;
        }
    }
    assert_eq!(counts, (180, 48));
}
