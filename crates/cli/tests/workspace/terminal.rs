use crate::fixture::{self, HOST, Host, Process};
use kade_client::terminal::Opening;
use kade_config::key::input as named_key;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::frame;
use kade_protocol::terminal::{
    Address, AttachMode, AttachRequest, CURSOR, Decoder, Event, FocusMode, Input, Intent,
    KeyAction, Position, RESUME, RESUMED, ResumeRequest, SnapshotMarker, USER_INPUT,
};
use kade_terminal::{Emulator, Update};
use std::io::BufReader;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, thread};

#[test]
fn cli_targets_an_explicit_host_and_exports_terminal_history() {
    let host = Host::new();
    let nested = host.path("nested-send");
    let nested_command = format!("'{HOST}' send --submit main 'touch {}'", nested.display());
    host.run(&["send", "--submit", "main", &nested_command]);
    fixture::wait_for("a command sent from the remote shell", || {
        nested.is_file().then_some(())
    });

    host.run(&[
        "send",
        "--submit",
        "main",
        "printf '\\033[31mearly-%s\\033[0m\\n' marker; seq 1 60; echo capture-ready",
    ]);

    let capture = |options: &[&str]| {
        let mut args = vec!["capture", "main"];
        args.extend_from_slice(options);
        host.run(&args)
    };
    let screen = fixture::wait_for("the completed output burst", || {
        let screen = capture(&["--screen"]);
        screen
            .lines()
            .any(|line| line == "capture-ready")
            .then_some(screen)
    });

    assert!(!screen.contains("early-marker"), "{screen}");
    assert!(capture(&["--scrollback"]).contains("early-marker"));
    assert!(capture(&["--scrollback", "--format", "vt"]).contains('\x1b'));
    let html = capture(&["--scrollback", "--format", "html"]);
    assert!(
        html.contains("early-marker") && html.contains('<'),
        "{html}"
    );
}

#[test]
fn reconnect_accepts_input_before_loading_a_long_build_log() {
    const LINES: usize = 20_000;
    const SUFFIX: &str = " compiling aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa OK";

    let host = Host::new();
    let script = format!("seq -f 'object-%06g{SUFFIX}' 1 {LINES}; echo build-complete");
    host.run(&["send", "--submit", "main", &script]);
    fixture::wait_for("last build line", || {
        host.run(&["capture", "main", "--screen"])
            .lines()
            .any(|line| line == "build-complete")
            .then_some(())
    });

    let check = |text: &str| {
        let mut lines = text.lines().filter(|line| line.starts_with("object-"));

        for index in 1..=LINES {
            assert_eq!(
                lines.next(),
                Some(format!("object-{index:06}{SUFFIX}").as_str())
            );
        }

        assert_eq!(lines.next(), None);
    };
    check(&host.run(&["capture", "main", "--scrollback"]));

    let mut stream = host.attach(AttachMode::Active, "main");
    let mut decoder = Decoder::default();
    let mut terminal = Emulator::try_new().unwrap();
    let marker = host.path("before-history");

    loop {
        let (op, bytes) = frame::read_frame(&mut stream).unwrap();
        let Some(event) = decoder.receive(op, bytes).unwrap() else {
            continue;
        };

        match terminal.apply(event).unwrap() {
            Update::Ready => {
                assert!(
                    terminal
                        .screen()
                        .unwrap()
                        .grid_text()
                        .contains("build-complete")
                );

                let command = format!("echo $$ > '{}'\r", marker.display());
                frame::write_frame(&mut stream, USER_INPUT, command.as_bytes()).unwrap();
                fixture::wait_for("shell input while history is paused", || {
                    marker.exists().then_some(())
                });
            }
            Update::HistoryComplete { .. } => break,
            Update::ReplayReady | Update::Exited => panic!("Expected a complete terminal snapshot"),
            _ => {}
        }
    }

    assert!(marker.exists());
    terminal.select_all().unwrap();
    check(&terminal.copy_selection().unwrap().unwrap());
}

#[test]
fn a_resume_replays_only_missing_output_and_resets_a_stale_generation() {
    let host = Host::new();
    let go = host.path("go");
    let sent = host.path("sent");
    let script = concat!(
        "while [ ! -f \"$1\" ] && [ -d \"${1%/*}\" ]; do sleep .03; done; ",
        "[ -f \"$1\" ] || exit; ",
        "printf 'written-while-detached\\n'; touch \"$2\"; sleep 8",
    );
    let name = host.run(&[
        "run",
        "--",
        "/bin/sh",
        "-c",
        script,
        "resume-fixture",
        go.to_str().unwrap(),
        sent.to_str().unwrap(),
    ]);
    let name = name.trim();

    let mut decoder = Decoder::default();
    let mut initial = fixture::connect(&host.socket);
    let process =
        Opening::bind(&mut initial, Address::Lookup.open(AttachMode::Watch, name)).unwrap();
    let resume = |position: Position| {
        let mut stream = fixture::connect(&host.socket);
        Opening::bind(
            &mut stream,
            AttachRequest::Resume {
                process,
                request: ResumeRequest {
                    name,
                    position,
                    mode: FocusMode::Watch,
                },
            },
        )
        .unwrap();
        stream
    };

    while decoder.position().is_none() {
        let (op, data) = frame::read_frame(&mut initial).unwrap();
        assert!(!matches!(
            decoder.receive(op, data).unwrap(),
            Some(Event::Exited)
        ));
    }

    let mut position = decoder.position().unwrap();
    drop(initial);

    fs::write(&go, []).unwrap();
    fixture::wait_for("output while disconnected", || sent.is_file().then_some(()));

    let mut unaddressed = host.open(RESUME, &position.request(name, FocusMode::Watch));
    assert_eq!(frame::read_frame(&mut unaddressed).unwrap().0, b'e');

    let mut resumed = resume(position);
    assert_eq!(
        frame::read_frame(&mut resumed).unwrap(),
        (RESUMED, position.encode().to_vec())
    );
    let expected = b"written-while-detached\r\n";
    let mut output = Vec::new();
    while output.len() < expected.len() {
        let (op, chunk) = frame::read_frame(&mut resumed).unwrap();
        assert_eq!(op, b'o');
        assert_ne!(chunk, b"");
        output.extend(chunk);
    }
    assert_eq!(output, expected);
    drop(resumed);

    let mut generation = position.0.stream().0;
    generation[0] ^= u8::MAX;
    position = Position::new(generation, position.0.revision());
    let mut reset = resume(position);
    let (op, data) = frame::read_frame(&mut reset).unwrap();
    assert_eq!(op, CURSOR);
    assert!(matches!(
        decoder.receive(op, data).unwrap(),
        Some(Event::Reset)
    ));

    loop {
        let (op, data) = frame::read_frame(&mut reset).unwrap();
        let event = decoder.receive(op, data).unwrap();
        if matches!(event, Some(Event::Snapshot(SnapshotMarker::Screen, _))) {
            break;
        }

        assert!(!matches!(event, Some(Event::Exited)));
    }
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "macOS revokes the terminal of every descendant when the shell exits"
)]
fn wait_reports_the_child_exit_while_a_descendant_keeps_the_terminal_open() {
    let host = Host::new();
    let script = concat!(
        "trap '' HUP; echo $$ > \"$1/pid\"; ",
        "(while [ -d \"$1\" ] && [ ! -f \"$1/release\" ]; do sleep .03; done; ",
        "printf 'output after exit\\n') </dev/null & exit 38",
    );
    let job = host.run(&[
        "run",
        "--",
        "/bin/sh",
        "-c",
        script,
        "child",
        host.root().to_str().unwrap(),
    ]);
    let job = job.trim();

    fixture::wait_for("direct child to exit", || {
        let pid = fs::read_to_string(host.path("pid")).ok()?;
        let pid = pid.strip_suffix('\n')?;
        (!fixture::alive(pid)).then_some(())
    });

    let result = host
        .command()
        .args(["wait", job, "--timeout", "500ms"])
        .output()
        .unwrap();
    fs::write(host.path("release"), []).unwrap();
    assert_eq!(result.status.code(), Some(38), "{result:?}");

    fixture::wait_for("descendant output", || {
        host.run(&["capture", job])
            .contains("output after exit")
            .then_some(())
    });
}

#[test]
fn a_detached_job_gets_terminal_replies_and_keeps_its_result() {
    use std::io::BufRead as _;

    let host = Host::new();
    let mut events = Process(
        host.command()
            .args(["api", "watch"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let stream = BufReader::new(events.0.stdout.take().unwrap());
    let (publish, receive) = mpsc::sync_channel(1);
    let event_reader = thread::spawn(move || {
        for line in stream.lines() {
            if publish.send(line).is_err() {
                break;
            }
        }
    });

    let next_event = || -> Catalog {
        let line = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    };

    let first = next_event();
    assert_eq!(first.terminals.len(), 1);
    assert_eq!(first.terminals[0].name, "main");

    let gate = host.path("run-job");
    let reply = host.path("cursor-reply");
    let script = concat!(
        "while [ ! -f \"$1\" ]; do sleep .03; done; ",
        "saved=$(stty -g </dev/tty); stty raw -echo </dev/tty; ",
        "printf '\\033[5;9H\\033[6n' >/dev/tty; ",
        "timeout --foreground 2 head -c 6 </dev/tty > \"$2\"; status=$?; ",
        "stty \"$saved\" </dev/tty; [ \"$status\" = 0 ] || exit \"$status\"; ",
        "printf 'detached cursor reply ok\\n'; exit 7",
    );
    let job = host.run(&[
        "run",
        "--",
        "/bin/sh",
        "-c",
        script,
        "cursor-fixture",
        gate.to_str().unwrap(),
        reply.to_str().unwrap(),
    ]);
    let job = job.trim();
    assert!(job.starts_with("job-"), "{job}");

    let launched = next_event();
    assert!(launched.version.revision > first.version.revision);
    assert!(launched.terminals.iter().any(|pane| pane.name == job));

    drop(receive);
    drop(events);
    event_reader.join().unwrap();
    fs::write(&gate, []).unwrap();

    let run_to_completion = |args: &[&str]| {
        Command::new("timeout")
            .args(["10", HOST])
            .args(args)
            .env("KADE_SOCKET", &host.socket)
            .output()
            .unwrap()
    };

    let waited = run_to_completion(&["wait", job]);
    let capture = host.run(&["capture", job]);
    assert_eq!(
        fs::read(reply).unwrap(),
        b"\x1b[5;9R",
        "{waited:?} {capture:?}"
    );
    assert_eq!(waited.status.code(), Some(7), "{waited:?}");
    assert!(capture.contains("detached cursor reply ok"), "{capture:?}");
    assert!(!capture.contains('\x1b'));

    let immediate = run_to_completion(&["run", "--wait", "--", "/bin/sh", "-c", "exit 9"]);
    assert_eq!(immediate.status.code(), Some(9));

    let large = run_to_completion(&["run", "--wait", "--", "/bin/sh", "-c", "seq 1 80000"]);
    assert!(large.status.success(), "{large:?}");
    let large = String::from_utf8(large.stdout).unwrap();
    let tail = host.run(&["capture", large.trim()]);
    assert!(tail.lines().any(|line| line == "80000"));
    assert!(tail.len() < 256 * 1024);
}

#[test]
fn late_kitty_release_does_not_type_into_the_next_prompt() {
    let host = Host::new();
    let script = concat!(
        "cd \"$1\"; stty raw -echo; printf '\\033[>3uKEYS-ON'; ",
        "head -c 10 > first; printf '\\033[<uKEYS-OFF'; ",
        "head -c 8 > next.part && mv next.part next",
    );
    let pane = host.job(script, &[]);
    let pane = pane.trim();

    let wait_for_mode = |marker: &str| {
        fixture::wait_for(marker, || {
            host.run(&["capture", pane]).contains(marker).then_some(())
        });
    };

    wait_for_mode("KEYS-ON");
    let mut stream = host.attach(AttachMode::Plain, pane);
    let release = || {
        let event = named_key("ctrl+d", KeyAction::Release).unwrap();
        Input::Intent(Intent::Key(event).into())
    };
    release().write(&mut stream).unwrap();

    wait_for_mode("KEYS-OFF");
    release().write(&mut stream).unwrap();
    for ch in "git diff".chars() {
        let event = named_key(&ch.to_string(), KeyAction::Press).unwrap();
        Input::Intent(Intent::Key(event).into())
            .write(&mut stream)
            .unwrap();
    }

    let next = fixture::wait_for("shell input", || fs::read(host.path("next")).ok());
    assert_eq!(fs::read(host.path("first")).unwrap(), b"\x1b[100;5:3u");
    assert_eq!(next, b"git diff");
}

#[test]
fn cli_sends_named_keys_in_the_live_terminal_mode() {
    let host = Host::new();

    for (label, mode, chord, expected) in [
        ("normal", "\\033[?1l", "up", b"\x1b[A".as_slice()),
        ("application", "\\033[?1h", "up", b"\x1bOA".as_slice()),
        ("shift", "", "shift+1", b"!".as_slice()),
        (
            "associated",
            "\\033[>31u",
            "shift+=",
            b"\x1b[61:43;2;43u".as_slice(),
        ),
    ] {
        let destination = host.path(label);
        let script = format!(
            "stty raw -echo; printf '{mode}READY-FOR-KEY'; dd bs=1 count={} of={} 2>/dev/null",
            expected.len(),
            destination.display()
        );

        let pane = host.run(&["run", "--", "/bin/sh", "-c", &script]);
        let pane = pane.trim();
        fixture::wait_for("terminal switches keyboard mode", || {
            host.run(&["capture", pane])
                .contains("READY-FOR-KEY")
                .then_some(())
        });

        host.run(&["send-key", pane, chord]);
        let bytes = fixture::wait_for("PTY receives the encoded key", || {
            let bytes = fs::read(&destination).ok()?;
            (bytes.len() == expected.len()).then_some(bytes)
        });
        assert_eq!(bytes, expected);
    }
}
