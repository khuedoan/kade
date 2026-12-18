use super::rig::Host;
use crate::blocks::terminal::{Output, Request};
use kade_protocol::terminal::{AttachMode, FOCUS_REPORT, GridSize, Input, PaneController};

#[test]
fn only_the_controller_can_report_focus_while_the_program_requests_it() {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    let watcher = host.attach(AttachMode::Watch);
    let lost = || Input::FocusReport(false);

    host.send(owner.id, lost());
    host.assert_no_write();

    host.step(Request::Output(Output::Display(
        b"\x1b[?1004h".as_slice().into(),
    )));
    host.send(watcher.id, lost());
    host.input_bytes(owner.id, FOCUS_REPORT, vec![2])
        .try_recv()
        .unwrap();
    host.assert_no_write();

    host.send(owner.id, lost());
    assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[O");
    host.send(owner.id, Input::FocusReport(true));
    assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[I");

    host.step(Request::Output(Output::Display(
        b"\x1b[?1004l".as_slice().into(),
    )));
    host.send(owner.id, lost());
    host.assert_no_write();

    host.send(owner.id, Input::Bytes(b"\x1b[I".to_vec()));
    assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[I");
}

#[test]
fn a_queued_focus_report_cannot_escape_into_the_next_prompt() {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    host.step(Request::Output(Output::Display(
        b"\x1b[?1004h".as_slice().into(),
    )));
    host.send(owner.id, Input::Bytes(b"busy".to_vec()));

    let accepted = host.input_bytes(owner.id, FOCUS_REPORT, vec![0]);
    assert!(accepted.try_recv().is_err());

    host.step(Request::Output(Output::Display(
        b"\x1b[?1004l".as_slice().into(),
    )));
    accepted.try_recv().unwrap();
    assert_eq!(host.writes.try_recv().unwrap(), b"busy");

    host.step(Request::Wake);
    host.assert_no_write();
}

#[test]
fn lean_focus_reports() {
    let traces = include_str!("../../../../tests/fixtures/focus-reports.tsv");
    assert_eq!(traces.lines().count(), 44);

    for line in traces.lines() {
        let [enabled, sender, changes, owner, deliver]: [&str; 5] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        for bytes in [b"\x1b[I", b"\x1b[O"] {
            let mut host = Host::new(1);
            let primary = host.attach(AttachMode::Active);
            let other = host.attach(AttachMode::Watch);
            let ids = [primary.id, other.id];

            let mode = |enabled| {
                let bytes: &[u8] = if enabled {
                    b"\x1b[?1004h"
                } else {
                    b"\x1b[?1004l"
                };
                Request::Output(Output::Display(bytes.into()))
            };

            host.step(mode(enabled.parse().unwrap()));
            let id = ids[sender.parse::<usize>().unwrap()];
            host.send(id, Input::FocusReport(bytes == b"\x1b[I"));

            for action in changes.bytes() {
                match action {
                    b'a' => host.send(primary.id, Input::Focus),
                    b'b' => host.send(other.id, Input::Focus),
                    b'e' | b'd' => host.step(mode(action == b'e')),
                    b'-' => (),
                    _ => panic!("unknown focus trace {line}"),
                }
            }

            assert_eq!(
                host.status().controller.map(PaneController::attachment),
                Some(ids[owner.parse::<usize>().unwrap()]),
                "{line}"
            );

            let expected = deliver.parse::<bool>().unwrap().then_some(bytes.as_slice());
            assert_eq!(host.writes.try_recv().ok().as_deref(), expected, "{line}");
            host.assert_no_write();
        }
    }
}

#[test]
fn a_busy_pty_receives_queries_in_order_and_the_latest_size() {
    let mut host = Host::new(1);
    let viewer = host.attach(AttachMode::Active);
    host.send(viewer.id, Input::SnapshotApplied);
    host.send(viewer.id, Input::Bytes(b"busy".to_vec()));

    host.step(Request::Output(Output::Display(
        b"\x1b[?2048h\x1b[5n\x1b[6n".as_slice().into(),
    )));
    host.send(
        viewer.id,
        Input::Fit(
            GridSize {
                columns: 100,
                rows: 30,
            }
            .try_into()
            .unwrap(),
        ),
    );

    assert_eq!(host.writes.try_recv().unwrap(), b"busy");

    for expected in [b"\x1b[0n\x1b[1;1R".as_slice(), b"\x1b[48;30;100;570;900t"] {
        host.step(Request::Wake);
        assert_eq!(host.writes.try_recv().as_deref(), Ok(expected));
    }

    host.step(Request::Wake);
    host.assert_no_write();
}

#[test]
fn in_band_resize_reaches_an_idle_program_once() {
    let grid = GridSize {
        columns: 120,
        rows: 40,
    };

    for mode in [AttachMode::Active, AttachMode::Plain] {
        let mut host = Host::new(1);
        let viewer = host.attach(mode);
        if mode == AttachMode::Active {
            host.send(viewer.id, Input::SnapshotApplied);
        }

        host.step(Request::Output(Output::Display(
            b"\x1b[?2048h".as_slice().into(),
        )));
        if mode == AttachMode::Active {
            assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[48;24;80;456;720t");
        } else {
            host.assert_no_write();
        }

        host.send(viewer.id, Input::Fit(grid.try_into().unwrap()));
        assert_eq!(GridSize::from(host.pane.block.grid), grid);
        if mode == AttachMode::Active {
            assert_eq!(host.writes.try_recv().unwrap(), b"\x1b[48;40;120;760;1080t");
        }

        host.step(Request::Output(Output::Display(
            b"redraw\x1b[?2048l".as_slice().into(),
        )));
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
        host.assert_no_write();
    }
}

#[test]
fn lean_reply_traces() {
    let normal_grid = GridSize {
        columns: 100,
        rows: 30,
    };
    let large_grid = GridSize {
        columns: 120,
        rows: 40,
    };

    let traces = include_str!("../../../../tests/fixtures/replies.tsv");
    assert_eq!(traces.lines().count(), 96);

    for line in traces.lines() {
        let (trace, expected) = line.split_once('\t').unwrap();

        for mode in [AttachMode::Active, AttachMode::Plain] {
            let mut host = Host::new(1);
            let viewer = host.attach(mode);
            if mode == AttachMode::Active {
                host.send(viewer.id, Input::SnapshotApplied);
            }
            host.send(viewer.id, Input::Fit(normal_grid.try_into().unwrap()));
            host.send(viewer.id, Input::Bytes(b"busy".to_vec()));

            let mut enabled = false;
            let mut large = false;

            for action in trace.bytes() {
                let bytes: &[u8] = match action {
                    b'm' => {
                        enabled = !enabled;
                        if enabled {
                            b"\x1b[?2048h"
                        } else {
                            b"\x1b[?2048l"
                        }
                    }
                    b'r' => {
                        large = !large;
                        let grid = if large {
                            Input::Fit(large_grid.try_into().unwrap())
                        } else {
                            Input::Fit(normal_grid.try_into().unwrap())
                        };
                        host.send(viewer.id, grid);
                        continue;
                    }
                    b'p' => b"\x1b[6n",
                    b's' => b"\x1b[5n",
                    _ => panic!("Unknown reply trace {trace}"),
                };

                host.step(Request::Output(Output::Display(bytes.into())));
            }

            assert_eq!(host.writes.try_recv().unwrap(), b"busy", "{line}");

            if mode == AttachMode::Active && expected != "-" {
                let bytes = format!("\x1b{}", expected.replace('|', "\x1b"));
                assert_eq!(drain(&mut host), bytes.as_bytes(), "{line}");
            }

            host.step(Request::Wake);
            host.assert_no_write();
        }
    }
}

#[test]
fn a_query_burst_can_finish_before_the_program_reads_its_input() {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    host.send(owner.id, Input::Bytes(b"busy".to_vec()));
    for _ in 0..50 {
        host.step(Request::Output(Output::Display(
            b"\x1b[6n".repeat(1000).into(),
        )));
    }
    assert_eq!(host.writes.try_recv().unwrap(), b"busy");
    let bytes = drain(&mut host);
    assert_eq!(bytes.len(), 50_000 * 6);
    assert_eq!(bytes, b"\x1b[1;1R".repeat(50_000));
}

fn drain(host: &mut Host) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        host.step(Request::Wake);
        let Ok(batch) = host.writes.try_recv() else {
            return bytes;
        };
        bytes.extend(batch);
    }
}
