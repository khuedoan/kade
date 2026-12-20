use crate::fixture::{self, Host};
use crate::support;
use kade_protocol::Rejection;
use kade_protocol::api::block::BlockEvent;
use kade_protocol::api::request::BlockRequest;

use kade_protocol::api::request::ApiRequest;
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_protocol::terminal::{AttachMode, Claim, ControlState, Input, USER_INPUT};
use std::io::{ErrorKind, Read as _, Write as _};
use std::time::Duration;
use std::{fs, thread};

#[test]
fn interrupt_reaches_the_foreground_job_while_the_controller_stops_reading() {
    let host = Host::new();
    let script = concat!(
        "cd \"$1\"; stty -echo -icanon isig noflsh; ",
        "trap ': > interrupted; exit 0' INT; ",
        "printf ready; head -c1 > /dev/null; ",
        "head -c 32768 /dev/zero; : > burst; seq 1 2000000; : > completed",
    );
    let job = host.job(script, &[]);
    let ready = host.path("burst");
    let interrupted = host.path("interrupted");

    let mut stream = host.attach(AttachMode::Active, &job);

    loop {
        let (op, data) = frame::read_frame(&mut stream).unwrap();
        assert!(!matches!(op, b'e' | b'x'), "{data:?}");
        if op == b'm' {
            break;
        }
    }

    frame::write_frame(&mut stream, USER_INPUT, b"0").unwrap();
    fixture::wait_for("foreground output", || ready.exists().then_some(()));
    thread::sleep(Duration::from_millis(150));
    frame::write_frame(&mut stream, USER_INPUT, b"\x03").unwrap();

    for _ in 0..100 {
        if interrupted.exists() {
            break;
        }

        thread::sleep(Duration::from_millis(10));
    }

    assert!(interrupted.exists(), "Ctrl+C waited for the display");
    assert!(!host.path("completed").exists());
}

#[test]
fn an_expired_output_stream_closes_and_the_next_controller_can_type() {
    let host = Host::new();
    let script = concat!(
        "cd \"$1\"; stty raw -echo; printf ready; : > ready; head -c1 > /dev/null; ",
        "head -c 4194304 /dev/zero; : > sent; head -c1 > received",
    );
    let job = host.job(script, &[]);
    fixture::wait_for("terminal reader", || {
        host.path("ready").exists().then_some(())
    });

    let mut stream = host.attach(AttachMode::Plain, &job);
    assert_eq!(
        frame::read_frame(&mut stream).unwrap(),
        (b'o', b"ready".to_vec())
    );

    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    frame::write_frame(&mut stream, USER_INPUT, b"0").unwrap();
    fixture::wait_for("stalled attachment to expire", || {
        host.path("sent").exists().then_some(())
    });

    let mut partial = Vec::new();
    stream
        .read_to_end(&mut partial)
        .expect("expired stream must reach EOF");
    assert!(!partial.is_empty() && partial.len() < 4 * 1024 * 1024);

    let mut next = host.attach(AttachMode::Active, &job);
    frame::write_frame(&mut next, USER_INPUT, b"K").unwrap();
    fixture::wait_for("new controller input", || {
        (fs::read(host.path("received")).ok()?.as_slice() == b"K").then_some(())
    });
}

#[test]
fn a_paused_viewer_receives_every_line_of_a_large_output_burst() {
    const LINES: usize = 300_000;

    let host = Host::new();
    let mut stream = host.attach(AttachMode::Active, "main");

    loop {
        let (op, data) = frame::read_frame(&mut stream).unwrap();
        assert!(!matches!(op, b'e' | b'x'), "{data:?}");
        if op == b'd' {
            break;
        }
    }

    frame::write_frame(&mut stream, b'g', b"").unwrap();
    let script = format!("seq 1 {LINES}; printf 'burst-%s\\n' complete\n");
    frame::write_frame(&mut stream, b'i', script.as_bytes()).unwrap();
    thread::sleep(Duration::from_millis(500));

    let marker = b"burst-complete\r\n";
    let mut output = Vec::new();
    loop {
        let (op, data) = frame::read_frame(&mut stream).unwrap();
        assert_eq!(op, b'o', "{data:?}");

        let look_behind = output.len().saturating_sub(marker.len() - 1);
        output.extend(data);
        if output[look_behind..]
            .windows(marker.len())
            .any(|bytes| bytes == marker)
        {
            break;
        }
    }

    let mut expected = Vec::new();
    for line in 1..=LINES {
        write!(expected, "{line}\r\n").unwrap();
    }

    // The macOS terminal driver can repeat a carriage return when its buffer is full.
    let stdout = String::from_utf8(output).unwrap().replace("\r\r\n", "\r\n");
    assert!(stdout.contains(str::from_utf8(&expected).unwrap()));
}

#[test]
fn a_full_pty_writer_preserves_the_programs_terminal_queries() {
    let host = Host::new();
    let script = concat!(
        "cd \"$1\"; stty raw -echo; : > ready; ",
        "while [ ! -f query ]; do sleep .01; done; ",
        "printf '\\033[H\\033[?2048h\\033[5n'; ",
        "awk 'BEGIN {for (i=0; i<50000; i++) printf \"\\033[6n\"}'; printf requested; ",
        "while [ ! -f read ]; do sleep .01; done; exec cat > received",
    );
    let name = host.job(script, &[]);
    fixture::wait_for("raw terminal", || host.path("ready").exists().then_some(()));

    // Stop at an explicit rejection. The amount of PTY buffering depends on the kernel.
    let command = ApiRequest::Block(BlockRequest::Event {
        process: host.process(&name),
        event: BlockEvent::Text("a".repeat(FRAME_LIMIT)),
    });
    let mut accepted = 0;
    loop {
        let mut stream = fixture::send(&host.socket, &command);
        let (op, reason) = frame::read_frame(&mut stream).unwrap();
        if op == b'e' {
            assert!(
                Rejection::decode(&reason)
                    .unwrap()
                    .to_string()
                    .contains("Terminal input queue is full")
            );
            break;
        }

        assert_eq!(op, b'x', "{reason:?}");
        accepted += FRAME_LIMIT;
        assert!(accepted < 4 * 1024 * 1024, "PTY input did not stop");
    }

    assert!(accepted >= FRAME_LIMIT);

    fs::write(host.path("query"), []).unwrap();
    fixture::wait_for("terminal queries before the writer resumes", || {
        host.run(&["capture", &name])
            .contains("requested")
            .then_some(())
    });

    fs::write(host.path("read"), []).unwrap();
    let mut replies = b"\x1b[48;24;80;456;720t\x1b[0n".to_vec();
    replies.extend(b"\x1b[1;1R".repeat(50_000));
    let bytes = fixture::wait_for("size, status and cursor replies", || {
        fs::read(host.path("received"))
            .ok()
            .filter(|data| data.len() >= accepted + replies.len())
    });

    assert!(
        bytes[..accepted].iter().all(|&b| b == b'a'),
        "Input changed while blocked"
    );
    assert_eq!(&bytes[accepted..], replies);
}

#[test]
fn a_large_paste_waits_for_the_pty_and_delivers_every_byte() {
    let host = Host::new();
    let ready = host.path("ready");
    let read = host.path("read");
    let received = host.path("received");

    let mut payload = b"\x1b[200~".to_vec();
    payload.extend(b"terminal paste content\n".repeat(100_000));
    payload.extend(b"\x1b[201~");

    let script = concat!(
        "cd \"$1\"; stty raw -echo; printf 'ready for input\\n'; : > ready; ",
        "while [ ! -f read ]; do sleep .03; done; ",
        "head -c \"$2\" > received.part && mv received.part received",
    );
    let name = host.job(script, &[&payload.len().to_string()]);
    let name = name.as_str();
    fixture::wait_for("raw PTY reader", || ready.is_file().then_some(()));

    let mut stream = host.attach(AttachMode::Plain, name);
    let (op, data) = frame::read_frame(&mut stream).unwrap();
    assert_eq!(op, b'o', "{data:?}");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    thread::scope(|scope| {
        let delivery = scope.spawn(|| {
            for chunk in payload.chunks(FRAME_LIMIT) {
                frame::write_frame(&mut stream, b'i', chunk).unwrap();
            }
        });

        thread::sleep(Duration::from_millis(250));
        let capture = host.run(&["capture", name]);
        let was_waiting = !delivery.is_finished();

        fs::write(&read, []).unwrap();
        delivery.join().unwrap();

        assert!(capture.contains("ready for input"), "{capture:?}");
        assert!(was_waiting, "The paste did not wait for the PTY reader");
    });

    let actual = fixture::wait_for("complete paste", || fs::read(&received).ok());
    assert_eq!(actual.len(), payload.len());
    assert!(actual == payload, "The PTY received different bytes");
}

#[test]
fn taking_control_disconnects_a_blocked_paste_before_the_pty_resumes() {
    let host = Host::new();
    let script = concat!(
        "cd \"$1\"; stty raw -echo; : > ready; ",
        "while [ ! -f read ]; do sleep .03; done; exec cat > received",
    );
    let name = host.job(script, &[]);
    fixture::wait_for("raw PTY reader", || {
        host.path("ready").is_file().then_some(())
    });

    let attach = || host.attach(AttachMode::Watch, &name);
    let mut old = attach();
    let mut next = attach();
    super::control::set_claim(&mut old, Claim::Take, 1, ControlState::Controlling);
    super::control::set_claim(&mut next, Claim::Request, 2, ControlState::Waiting);

    old.set_write_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let blocked = Input::Bytes(vec![b'x'; 4 * 1024 * 1024])
        .write(&mut old)
        .unwrap_err();
    assert!(
        matches!(blocked.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        "{blocked}"
    );

    super::control::set_claim(&mut next, Claim::Take, 2, ControlState::Controlling);

    let mut tail = Vec::new();
    if let Err(error) = old.read_to_end(&mut tail) {
        assert_eq!(error.kind(), ErrorKind::ConnectionReset, "{error}");
    }

    Input::Bytes(b"new owner".to_vec())
        .write(&mut next)
        .unwrap();
    fs::write(host.path("read"), []).unwrap();
    super::control::set_claim(&mut next, Claim::Request, 2, ControlState::Controlling);

    fixture::wait_for("input from the new controller", || {
        let bytes = fs::read(host.path("received")).ok()?;
        let paste = bytes.strip_suffix(b"new owner")?;
        assert!(!paste.is_empty() && paste.iter().all(|byte| *byte == b'x'));
        Some(())
    });
}

#[test]
fn a_job_delivers_its_last_bytes_and_exit_to_both_viewers() {
    const BYTES: usize = 256 * 1024;

    let host = Host::new();
    let job = host.job(
        &format!(
            r#"cd "$1"; stty raw -echo; touch ready; head -c 1 >/dev/null; head -c {BYTES} /dev/zero"#
        ),
        &[],
    );
    fixture::wait_for("raw terminal", || host.path("ready").exists().then_some(()));

    let attach = |op| {
        let mut stream = host.attach(op, &job);
        while frame::read_frame(&mut stream).unwrap().0 != b'd' {}
        stream
    };
    let paused = attach(AttachMode::Watch);
    let mut active = attach(AttachMode::Active);
    frame::write_frame(&mut active, USER_INPUT, b"!").unwrap();

    for mut stream in [active, paused] {
        let mut count = 0;
        loop {
            let (op, bytes) = frame::read_frame(&mut stream).unwrap();
            if op == b'x' {
                assert!(bytes.is_empty(), "unexpected exit data {bytes:?}");
                break;
            }

            assert_eq!(op, b'o');
            assert!(bytes.iter().all(|byte| *byte == 0));
            count += bytes.len();
        }

        assert_eq!(count, BYTES);
        support::expect_eof(&mut stream);
    }
}
