use crate::fixture::{self, Host, Process};
use crate::support;
use kade_protocol::frame;
use kade_protocol::terminal::{
    AttachMode, CONTROL_CLAIM, CONTROL_STATE, CONTROL_STATUS, CONTROL_WATCH, Claim, ControlState,
    GridSize, Input, PaneControlStatus, PaneController, SIZE_STATE, USER_INPUT,
};
use serde::de::DeserializeOwned;
use std::io::{BufReader, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, thread};

#[track_caller]
fn wait_for(stream: &mut UnixStream, kind: u8) {
    loop {
        let (op, data) = frame::read_frame(stream).unwrap();
        assert!(!matches!(op, b'e' | b'x'), "{data:?}");
        if op == kind {
            return;
        }
    }
}

/// Accept the first screen, so the host can use the size of this viewer.
fn attach(host: &Host, operation: AttachMode) -> UnixStream {
    let mut stream = host.attach(operation, "main");
    wait_for(&mut stream, b'd');
    Input::SnapshotApplied.write(&mut stream).unwrap();
    stream
}

#[test]
fn a_warm_viewer_takes_control_only_on_user_input_or_explicit_focus() {
    fn settle(stream: &mut UnixStream) {
        frame::write_frame(stream, CONTROL_WATCH, b"").unwrap();
        wait_for(stream, CONTROL_STATUS);
    }

    let host = Host::new();
    let attach = |operation, grid: GridSize| {
        let mut stream = attach(&host, operation);
        Input::Fit(grid.try_into().unwrap())
            .write(&mut stream)
            .unwrap();
        stream
    };

    let mut first = attach(AttachMode::Active, GridSize::INITIAL);
    let mut second = attach(
        AttachMode::Active,
        GridSize {
            columns: 90,
            rows: 42,
        },
    );
    settle(&mut second);

    let mut passive = attach(
        AttachMode::Watch,
        GridSize {
            columns: 60,
            rows: 18,
        },
    );
    let rejected = host.path("rejected");
    let command = format!("touch {}\n", rejected.display());
    frame::write_frame(&mut passive, b'i', command.as_bytes()).unwrap();
    settle(&mut passive);

    let measure = |stream: &mut UnixStream, operation, name, expected| {
        let destination = host.path(name);
        let command = format!("stty size > {}\n", destination.display());
        frame::write_frame(stream, operation, command.as_bytes()).unwrap();

        let measured = fixture::wait_for("controlling PTY dimensions", || {
            let value = fs::read_to_string(&destination).ok()?;
            (!value.is_empty()).then_some(value)
        });
        assert_eq!(measured.trim(), expected);
    };

    measure(&mut second, b'i', "before", "42 90");
    assert!(!rejected.exists(), "passive attachment sent ordinary input");
    measure(&mut passive, USER_INPUT, "promoted", "18 60");

    let reclaimed = host.path("reclaimed");
    let command = format!("touch {}\n", reclaimed.display());
    frame::write_frame(&mut first, b'f', b"").unwrap();
    frame::write_frame(&mut first, b'i', command.as_bytes()).unwrap();
    fixture::wait_for("initial viewer reclaimed input", || {
        reclaimed.is_file().then_some(())
    });
}

#[track_caller]
fn wait_state(stream: &mut UnixStream, state: ControlState) {
    wait_claim(stream, CONTROL_STATE, state);
}

#[track_caller]
fn wait_claim(stream: &mut UnixStream, kind: u8, state: ControlState) {
    loop {
        let (op, data) = frame::read_frame(stream).unwrap();
        assert!(!matches!(op, b'e' | b'x'), "{data:?}");
        if op == kind && data == [state as u8] {
            break;
        }
    }
}

#[test]
fn one_viewer_can_size_another_viewers_shell_without_receiving_input() {
    let host = Host::new();
    let mut keyboard = attach(&host, AttachMode::Active);
    Input::Fit(GridSize::INITIAL.try_into().unwrap())
        .write(&mut keyboard)
        .unwrap();
    set_claim(&mut keyboard, Claim::Take, 1, ControlState::Controlling);

    let mut display = attach(&host, AttachMode::Watch);
    let wide = GridSize {
        columns: 121,
        rows: 44,
    };
    Input::Resize(wide.try_into().unwrap())
        .write(&mut display)
        .unwrap();
    let mut claim = |action, state| {
        Input::ClaimSize(action).write(&mut display).unwrap();
        wait_claim(&mut display, SIZE_STATE, state);
    };
    let mut measure = |name: &str, expected: &str| {
        let file = host.path(name);
        let command = format!("stty size > '{}'\n", file.display());
        Input::Bytes(command.into_bytes())
            .write(&mut keyboard)
            .unwrap();
        let actual = fixture::wait_for("PTY dimensions from the keyboard owner", || {
            fs::read_to_string(&file).ok().filter(|s| !s.is_empty())
        });
        assert_eq!(actual.trim(), expected);
    };
    claim(Claim::Request, ControlState::Waiting);
    measure("waiting", "24 80");
    claim(Claim::Take, ControlState::Controlling);
    measure("taken", "44 121");
    claim(Claim::Release, ControlState::Watching);
    measure("released", "24 80");
}

#[track_caller]
pub(super) fn set_claim(stream: &mut UnixStream, claim: Claim, key: u8, state: ControlState) {
    Input::ClaimControl(claim, [key; 16]).write(stream).unwrap();
    wait_state(stream, state);
}

#[test]
fn an_overlapping_reconnect_keeps_the_owner_and_waiter_order() {
    let host = Host::new();
    let attach = || host.attach(AttachMode::Watch, "main");
    let mut original = attach();
    set_claim(&mut original, Claim::Take, 1, ControlState::Controlling);
    let mut first = attach();
    set_claim(&mut first, Claim::Request, 2, ControlState::Waiting);
    let mut second = attach();
    set_claim(&mut second, Claim::Request, 3, ControlState::Waiting);

    let status = || -> PaneControlStatus { host.json(&["block", "control", "main", "status"]) };
    let queued = status();
    set_claim(&mut first, Claim::Request, 2, ControlState::Waiting);
    assert_eq!(status(), queued);

    let mut replacement = attach();
    set_claim(
        &mut replacement,
        Claim::Request,
        1,
        ControlState::Controlling,
    );
    drop(original);
    assert_eq!(status().waiting, queued.waiting);

    let file = host.path("writer");
    Input::UserBytes(format!("echo owner > {}\n", file.display()).into_bytes())
        .write(&mut replacement)
        .unwrap();
    fixture::wait_for("replacement writes to shell", || {
        (fs::read_to_string(&file).ok()?.trim() == "owner").then_some(())
    });

    set_claim(&mut replacement, Claim::Release, 1, ControlState::Watching);
    wait_state(&mut second, ControlState::Controlling);
}

#[test]
fn release_cancels_recovery_and_a_reconnected_waiter_keeps_its_place() {
    let host = Host::new();
    let attach = || attach(&host, AttachMode::Watch);
    let mut first = attach();
    let mut second = attach();
    let mut third = attach();

    let measure = |stream: &mut UnixStream, marker, expected| {
        let destination = host.path(marker);
        Input::Bytes(format!("stty size > {}\n", destination.display()).into_bytes())
            .write(stream)
            .unwrap();

        let value = fixture::wait_for("controlling PTY dimensions", || {
            let value = fs::read_to_string(&destination).ok()?;
            (!value.is_empty()).then_some(value)
        });
        assert_eq!(value.trim(), expected);
    };

    Input::Fit(GridSize::INITIAL.try_into().unwrap())
        .write(&mut first)
        .unwrap();
    set_claim(&mut first, Claim::Take, 1, ControlState::Controlling);

    Input::Fit(
        GridSize {
            columns: 100,
            rows: 32,
        }
        .try_into()
        .unwrap(),
    )
    .write(&mut second)
    .unwrap();
    set_claim(&mut second, Claim::Request, 2, ControlState::Waiting);
    set_claim(&mut third, Claim::Request, 3, ControlState::Waiting);

    let rejected = host.path("rejected-claim");
    frame::write_frame(
        &mut second,
        USER_INPUT,
        format!("touch {}\n", rejected.display()).as_bytes(),
    )
    .unwrap();
    measure(&mut first, "initial-owner", "24 80");

    drop(first);
    wait_state(&mut third, ControlState::Controlling);
    set_claim(&mut third, Claim::Release, 3, ControlState::Watching);
    wait_state(&mut second, ControlState::Controlling);
    measure(&mut second, "automatic-handoff", "32 100");
    assert!(!rejected.exists());

    let mut first = attach();
    Input::Fit(GridSize::INITIAL.try_into().unwrap())
        .write(&mut first)
        .unwrap();
    set_claim(&mut first, Claim::Request, 1, ControlState::Waiting);
    measure(&mut second, "release-ended-recovery", "32 100");
    set_claim(&mut first, Claim::Take, 1, ControlState::Controlling);
    wait_state(&mut second, ControlState::Waiting);
    measure(&mut first, "reconnect-owner", "24 80");

    set_claim(&mut second, Claim::Take, 2, ControlState::Controlling);
    wait_state(&mut first, ControlState::Waiting);
    drop(first);

    let mut first = attach();
    set_claim(&mut first, Claim::Request, 1, ControlState::Waiting);
    measure(&mut second, "explicit-take", "32 100");

    set_claim(&mut second, Claim::Release, 2, ControlState::Watching);
    wait_state(&mut first, ControlState::Controlling);
}

#[test]
fn cli_pane_control_uses_the_live_claim_queue() {
    fn receive_records<T: DeserializeOwned + Send + 'static>(
        child: &mut Process,
    ) -> (mpsc::Receiver<T>, thread::JoinHandle<()>) {
        use std::io::BufRead as _;

        let output = child.0.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                send.send(serde_json::from_str::<T>(&line.unwrap()).unwrap())
                    .unwrap();
            }
        });

        (receive, reader)
    }

    let host = Host::new();
    let mut viewer = host.attach(AttachMode::Watch, "main");
    Input::ClaimControl(Claim::Take, [1; 16])
        .write(&mut viewer)
        .unwrap();

    loop {
        if frame::read_frame(&mut viewer).unwrap()
            == (CONTROL_STATE, vec![ControlState::Controlling as u8])
        {
            break;
        }
    }

    let status = || -> PaneControlStatus { host.json(&["block", "control", "main", "status"]) };
    let original = status().controller;
    assert!(matches!(original, Some(PaneController::Explicit { .. })));

    let read_records = |operation| {
        Process(
            host.command()
                .args(["block", "control", "main", operation])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };

    let mut watcher = read_records("watch");
    let (reports, report_reader) = receive_records::<PaneControlStatus>(&mut watcher);
    let report = || reports.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(report(), status());

    let mut client = read_records("request");
    let mut input = client.0.stdin.take().unwrap();
    let (updates, reader) = receive_records::<ControlState>(&mut client);
    let next = || updates.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(next(), ControlState::Waiting);
    let queued = report();
    assert_eq!(queued, status());
    assert_eq!(queued.controller, original);
    assert_eq!(queued.waiting.len(), 1);

    input.write_all(b"take\n").unwrap();
    assert_eq!(next(), ControlState::Controlling);
    let taken = status();
    assert_eq!(report(), taken);
    assert_eq!(
        taken.controller,
        Some(PaneController::Explicit {
            attachment: queued.waiting[0]
        })
    );
    assert_eq!(taken.waiting.len(), 1);

    input.write_all(b"release\n").unwrap();
    assert_eq!(next(), ControlState::Watching);
    assert_eq!(report(), status());
    assert_eq!(
        status(),
        PaneControlStatus {
            controller: original,
            waiting: Vec::new(),
        }
    );

    drop(input);
    assert!(
        fixture::wait_for("CLI exits when standard input closes", || client
            .0
            .try_wait()
            .unwrap())
        .success()
    );
    reader.join().unwrap();

    drop(viewer);
    assert_eq!(
        report(),
        PaneControlStatus {
            controller: None,
            waiting: Vec::new()
        }
    );

    drop(watcher);
    report_reader.join().unwrap();
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "only Linux fails a write as soon as the peer stops reading"
)]
fn cli_stops_on_a_failed_claim_while_the_host_output_is_still_open() {
    use kade_protocol::terminal::{Address, BOUND};
    use std::io::Read as _;

    let runtime = fixture::private_runtime();
    let path = runtime.path().join("control.sock");
    let listener = support::listen(&path);
    let mut child = Process(
        fixture::cli(&path)
            .args(["block", "control", "main", "request"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let process = support::resolve_terminal(&listener, "main");
    let mut host = support::accept(&listener);
    assert_eq!(
        frame::read_frame(&mut host).unwrap(),
        (
            BOUND,
            Address::Bound(process)
                .open(AttachMode::Watch, "main")
                .encode()
        )
    );
    frame::write_frame(&mut host, BOUND, &[1; 48]).unwrap();
    let (op, data) = frame::read_frame(&mut host).unwrap();
    assert_eq!(op, CONTROL_CLAIM);
    assert_eq!(Claim::decode(&data).unwrap().0, Claim::Request);

    host.shutdown(Shutdown::Read).unwrap();
    writeln!(child.0.stdin.as_mut().unwrap(), "take").unwrap();
    assert!(!child.wait("the failed control write").success());

    let mut error = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(
        error.contains("Lost the pane control connection"),
        "{error}"
    );
}
