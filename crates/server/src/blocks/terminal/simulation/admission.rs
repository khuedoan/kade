use super::rig::Host;
use crate::blocks::terminal::{Frame, Output, Request};
use kade_config::key::input as named_key;
use kade_protocol::terminal::{AttachMode, INTENT, Input, Intent, KeyAction, ViewInput};
use std::iter;
use std::sync::mpsc::TryRecvError;

fn input(name: &str) -> Intent {
    if matches!(name, "up" | "enter") {
        return Intent::Key(named_key(name, KeyAction::Press).unwrap());
    }
    let (text, approved) = match name {
        "x" => ("x", None),
        "paste" => ("a\nb", None),
        "paste0" => ("a\nb", Some(false)),
        "paste1" => ("\x1b[201~", Some(true)),
        _ => panic!("unknown intent"),
    };
    Intent::Paste {
        text: text.into(),
        approved,
    }
}

#[test]
fn lean_input_admission() {
    for line in include_str!("../../../../tests/fixtures/admission.txt").lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [changes, filler, delivered, applied, name, expected] = fields[..] else {
            panic!("{line}")
        };
        let mut host = Host::new(1);
        let link = host.attach(AttachMode::Active);
        host.send(link.id, Input::SnapshotApplied);
        let changes = changes
            .split(',')
            .filter(|s| *s != "-")
            .map(|mode| match mode {
                "c1" => "\x1b[?1h",
                "b1" => "\x1b[?2004h",
                "b0" => "\x1b[?2004l",
                "l1" => "\x1b[20h",
                "l0" => "\x1b[20l",
                _ => panic!("{mode}"),
            });
        let padding = iter::repeat_n("x", filler.parse().unwrap());
        for (index, bytes) in changes.chain(padding).enumerate() {
            host.step(Request::Output(Output::Display(bytes.as_bytes().into())));
            if index < delivered.parse().unwrap() {
                link.delivery
                    .admit(link.output.try_recv().unwrap())
                    .unwrap();
            }
        }
        host.send(
            link.id,
            Input::Intent(ViewInput {
                applied: applied.parse().unwrap(),
                intent: input(name),
            }),
        );
        if link.output.is_full() {
            link.output.try_recv().unwrap();
            host.step(Request::Wake);
        }
        let result = if let Ok(bytes) = host.writes.try_recv() {
            bytes
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(",")
        } else if let Some(Frame(_, bytes)) = link
            .output
            .try_iter()
            .find(|Frame(kind, _)| *kind == INTENT)
        {
            assert!(bytes.is_empty(), "{line}");
            "rejected".into()
        } else {
            assert!(link.output.is_disconnected());
            "lagged".into()
        };
        assert_eq!(result, expected, "{line}");
        host.assert_no_write();
    }
}

#[test]
fn blocked_input_uses_modes_at_retry() {
    for name in ["enter", "paste"] {
        let mut host = Host::new(1);
        let owner = host.attach(AttachMode::Active);
        host.send(owner.id, Input::SnapshotApplied);
        host.step(Request::Output(Output::Display(
            b"\x1b[?2004h".as_slice().into(),
        )));
        host.send(owner.id, Input::Bytes(b"busy".to_vec()));
        let accepted = host.input_bytes(
            owner.id,
            INTENT,
            serde_json::to_vec(&ViewInput::from(input(name))).unwrap(),
        );
        assert!(matches!(accepted.try_recv(), Err(TryRecvError::Empty)));
        host.step(Request::Output(Output::Display(
            b"\x1b[20h\x1b[?2004l".as_slice().into(),
        )));
        assert_eq!(host.writes.try_recv().unwrap(), b"busy");
        host.step(Request::Wake);
        accepted.try_recv().unwrap();
        if name == "paste" {
            assert!(owner.output.try_iter().any(|Frame(kind, _)| kind == INTENT));
        } else {
            assert_eq!(host.writes.try_recv().unwrap(), b"\r\n");
        }
        host.assert_no_write();
    }
}

#[test]
fn replay_without_a_screen_rejects_input_and_keeps_the_viewer() {
    let mut host = Host::new(1);
    host.pane.block.discard_screen();
    let link = host.attach(AttachMode::Active);
    host.send(link.id, Input::SnapshotApplied);
    for name in ["up", "paste", "enter"] {
        host.send(link.id, Input::Intent(input(name).into()));
        assert_eq!(link.output.try_recv().unwrap().0, INTENT);
        host.assert_no_write();
    }
    host.step(Request::Output(Output::Display(
        b"still here".as_slice().into(),
    )));
    assert_eq!(&*link.output.try_recv().unwrap().1, b"still here");
}

#[test]
fn queued_input_cannot_claim_an_unseen_change_or_outlive_the_view_window() {
    use crate::blocks::terminal::OUTPUT_QUEUE;
    let mut host = Host::new(2);
    let link = host.attach(AttachMode::Active);
    host.send(link.id, Input::SnapshotApplied);
    let command = |applied| {
        Input::Intent(ViewInput {
            applied,
            intent: input("x"),
        })
    };
    host.step(Request::Output(Output::Display(b"a".as_slice().into())));
    host.send(link.id, command(1));
    host.assert_no_write();
    assert!(
        link.delivery
            .admit(link.output.try_recv().unwrap())
            .is_some()
    );
    assert_eq!(link.output.try_recv().unwrap().0, INTENT);
    host.send(link.id, command(1));
    assert_eq!(host.writes.try_recv().unwrap(), b"x");
    for _ in 0..OUTPUT_QUEUE {
        host.step(Request::Output(Output::Display(b"b".as_slice().into())));
        assert!(
            link.delivery
                .admit(link.output.try_recv().unwrap())
                .is_some()
        );
    }
    host.send(link.id, command(0));
    host.assert_no_write();
    assert_eq!(link.output.try_recv().unwrap().0, INTENT);
    host.send(link.id, command(1));
    assert_eq!(host.writes.try_recv().unwrap(), b"x");
}

#[test]
fn the_controller_can_type_while_live_output_waits_for_its_screen() {
    use crate::blocks::terminal::{ATTACHMENT_STALL_LIMIT, OUTPUT_QUEUE};
    use std::time::Instant;

    let mut host = Host::new(1);
    let link = host.attach(AttachMode::Active);
    host.send(link.id, Input::Progress(0));
    let now = Instant::now();
    let pause = OUTPUT_QUEUE / 2;
    for _ in 0..pause {
        assert!(host.pane.can_read_output(now));
        host.step(Request::Output(Output::Display(b".".as_slice().into())));
        link.delivery
            .admit(link.output.try_recv().unwrap())
            .unwrap();
    }

    assert!(!host.pane.can_read_output(now));
    host.send(link.id, Input::Progress(pause as u64 + 1));
    assert!(!host.pane.can_read_output(now));
    host.send(link.id, Input::Intent(input("x").into()));
    assert_eq!(host.writes.try_recv().unwrap(), b"x");
    host.send(link.id, Input::Progress(1));
    host.send(link.id, Input::Progress(0));
    assert!(host.pane.can_read_output(now));

    host.step(Request::Output(Output::Display(b".".as_slice().into())));
    assert!(!host.pane.can_read_output(now));
    let expired = now + ATTACHMENT_STALL_LIMIT;
    for _ in pause..OUTPUT_QUEUE {
        assert!(host.pane.can_read_output(expired));
        host.step(Request::Output(Output::Display(b".".as_slice().into())));
        link.delivery
            .admit(link.output.try_recv().unwrap())
            .unwrap();
    }
    host.send(link.id, Input::Intent(input("x").into()));
    host.assert_no_write();
    assert!(link.output.try_iter().any(|Frame(kind, _)| kind == INTENT));
}

#[test]
fn progress_follows_control_without_giving_the_observer_focus() {
    use crate::blocks::terminal::OUTPUT_QUEUE;

    use std::time::Instant;

    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    let observer = host.attach(AttachMode::Watch);
    host.send(observer.id, Input::Progress(0));
    let now = Instant::now();
    for _ in 0..OUTPUT_QUEUE / 2 {
        host.step(Request::Output(Output::Display(b".".as_slice().into())));
        for link in [&owner, &observer] {
            link.delivery
                .admit(link.output.try_recv().unwrap())
                .unwrap();
        }
    }
    assert!(host.pane.can_read_output(now));
    host.send(observer.id, Input::Focus);
    assert!(!host.pane.can_read_output(now));
    host.step(Request::Detach(observer.id));
    assert!(host.pane.can_read_output(now));
}

#[test]
fn paste_confirmation_is_bound_to_the_attachment_revision_and_original_text() {
    let mut host = Host::new(4);
    let first = host.attach(AttachMode::Active);
    let stage = |number| {
        Input::Intent(
            Intent::Stage {
                number,
                text: "one\ntwo".into(),
                bracketed: false,
            }
            .into(),
        )
    };
    let confirm = |number| Input::Intent(Intent::Confirm(number).into());
    host.send(first.id, stage(1));
    host.assert_no_write();
    host.send(first.id, confirm(1));
    assert_eq!(host.writes.try_recv().unwrap(), b"one\rtwo");
    host.send(first.id, confirm(1));
    host.send(first.id, stage(1));
    host.send(first.id, confirm(1));
    host.assert_no_write();
    host.send(first.id, stage(2));
    let other = host.attach(AttachMode::Active);
    host.send(other.id, confirm(2));
    host.assert_no_write();
    host.send(other.id, stage(3));
    host.step(Request::Output(Output::Display(
        b"change".as_slice().into(),
    )));
    while let Ok(frame) = other.output.try_recv() {
        other.delivery.admit(frame).unwrap();
    }
    host.send(
        other.id,
        Input::Intent(ViewInput {
            applied: 1,
            intent: Intent::Confirm(3),
        }),
    );
    host.send(other.id, confirm(3));
    host.assert_no_write();
}

#[test]
fn lean_paste_approval() {
    for trace in include_str!("../../../../tests/fixtures/approval.txt").lines() {
        let mut host = Host::new(1);
        let mut link = host.attach(AttachMode::Active);
        for step in trace.split_whitespace() {
            let (action, expected) = step.split_once(':').unwrap();
            match action {
                "new" => {
                    host.step(Request::Detach(link.id));
                    link = host.attach(AttachMode::Active);
                }
                "switch" => {
                    let other = host.attach(AttachMode::Active);
                    host.step(Request::Detach(other.id));
                }
                _ => {
                    let number = action[1..].parse().unwrap();
                    let intent = match action.as_bytes()[0] {
                        b's' => Intent::Stage {
                            number,
                            text: format!("{number}\n"),
                            bracketed: false,
                        },
                        b'c' => Intent::Confirm(number),
                        _ => panic!("{trace}"),
                    };
                    host.send(link.id, Input::Intent(intent.into()));
                }
            }
            if expected != "0" {
                assert_eq!(
                    host.writes.try_recv().unwrap(),
                    format!("{expected}\r").as_bytes(),
                    "{trace}"
                );
            }
            host.assert_no_write();
        }
    }
}

#[test]
fn keyboard_and_committed_text_use_the_mode_at_pty_admission() {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    host.send(owner.id, Input::SnapshotApplied);
    for (intent, expected) in [
        (
            Intent::Key(named_key("a", KeyAction::Repeat).unwrap()),
            b"\x1b[97;1:2;97u".as_slice(),
        ),
        (Intent::Text("漢".into()), b"\x1b[0;1;28450u".as_slice()),
    ] {
        host.send(owner.id, Input::Bytes(b"busy".to_vec()));
        let accepted = host.input_bytes(
            owner.id,
            INTENT,
            serde_json::to_vec(&ViewInput::from(intent)).unwrap(),
        );
        assert_eq!(accepted.try_recv(), Err(TryRecvError::Empty));
        host.step(Request::Output(Output::Display(
            b"\x1b[>31u".as_slice().into(),
        )));
        assert_eq!(host.writes.try_recv().unwrap(), b"busy");
        host.step(Request::Wake);
        accepted.try_recv().unwrap();
        assert_eq!(host.writes.try_recv().unwrap(), expected);
        host.step(Request::Output(Output::Display(
            b"\x1b[<u".as_slice().into(),
        )));
    }
}

#[test]
fn release_never_takes_control_and_plain_mode_suppresses_it() {
    let mut host = Host::new(1);
    let first = host.attach(AttachMode::Active);
    let second = host.attach(AttachMode::Active);
    let release = || Input::Intent(Intent::Key(named_key("a", KeyAction::Release).unwrap()).into());
    host.send(second.id, Input::Focus);
    host.send(second.id, release());
    host.assert_no_write();
    host.step(Request::Output(Output::Display(
        b"\x1b[>11u".as_slice().into(),
    )));
    host.send(first.id, release());
    host.assert_no_write();
    host.send(second.id, release());
    assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[97;1:3u");
}

#[test]
fn pointer_uses_live_modes_and_hover_cannot_take_control() {
    use kade_protocol::terminal::{MouseAction, MouseButton};
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    let other = host.attach(AttachMode::Active);
    host.send(owner.id, Input::Focus);
    host.send(owner.id, Input::SnapshotApplied);
    let mouse = |action| Intent::Mouse {
        action,
        position: (2.5, 3.5),
        modifiers: 0,
    };
    host.step(Request::Output(Output::Display(
        b"\x1b[?1003h\x1b[?1006h".as_slice().into(),
    )));
    host.send(
        other.id,
        Input::Intent(mouse(MouseAction::Motion(None)).into()),
    );
    host.assert_no_write();
    host.send(
        owner.id,
        Input::Intent(mouse(MouseAction::Press(MouseButton::Left)).into()),
    );
    assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[<0;3;4M");
    host.send(owner.id, Input::Bytes(b"busy".to_vec()));
    let accepted = host.input_bytes(
        owner.id,
        INTENT,
        serde_json::to_vec(&ViewInput::from(mouse(MouseAction::Wheel(-2)))).unwrap(),
    );
    assert_eq!(accepted.try_recv(), Err(TryRecvError::Empty));
    host.step(Request::Output(Output::Display(
        b"\x1b[?1003l".as_slice().into(),
    )));
    accepted.try_recv().unwrap();
    assert_eq!(host.writes.try_recv().unwrap(), b"busy");
    host.step(Request::Wake);
    host.assert_no_write();
}

#[test]
fn input_fence_only_replies_to_the_requesting_attachment() {
    use kade_protocol::terminal::INPUT_FENCE;
    let mut host = Host::new(1);
    let first = host.attach(AttachMode::Active);
    let second = host.attach(AttachMode::Active);
    host.step(Request::Input(first.id, INPUT_FENCE, vec![]));
    let echoed = |frame: Frame| frame.0 == INPUT_FENCE && frame.1.is_empty();
    assert!(first.output.try_iter().any(echoed));
    assert!(!second.output.try_iter().any(echoed));
    host.assert_no_write();
}
