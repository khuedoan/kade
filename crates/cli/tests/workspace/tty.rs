use crate::fixture::{self, Host, Process};
use kade_protocol::terminal::GridSize;
use portable_pty::{self, PtySize};
use rustix::termios::{self, LocalModes};
use std::fs::{self, File};
use std::io::BufReader;
use std::sync::mpsc;
use std::thread;

fn size(grid: GridSize) -> PtySize {
    PtySize {
        rows: grid.rows,
        cols: grid.columns,
        ..PtySize::default()
    }
}

fn attach(host: &Host, tty: &File) -> Process {
    let mut child = Process(
        host.command()
            .arg("tty")
            .stdin(tty.try_clone().unwrap())
            .stdout(tty.try_clone().unwrap())
            .spawn()
            .unwrap(),
    );

    fixture::wait_for("the CLI enters raw mode", || {
        assert!(child.0.try_wait().unwrap().is_none());
        let local = termios::tcgetattr(tty).unwrap().local_modes;
        (!local.intersects(LocalModes::ICANON | LocalModes::ECHO)).then_some(())
    });

    child
}

#[test]
fn interactive_cli_restores_the_callers_terminal_and_reattaches_to_the_same_shell() {
    use std::io::{BufRead as _, Write as _};

    let host = Host::new();
    let pair = portable_pty::native_pty_system()
        .openpty(size(GridSize {
            columns: 91,
            rows: 27,
        }))
        .unwrap();

    let tty = File::options()
        .read(true)
        .write(true)
        .open(pair.master.tty_name().unwrap())
        .unwrap();

    let original = termios::tcgetattr(&tty).unwrap();
    let check_restored = || {
        let actual = termios::tcgetattr(&tty).unwrap();
        // The macOS kernel sets PENDIN by itself after a return to line input.
        assert_eq!(
            actual.local_modes - LocalModes::PENDIN,
            original.local_modes - LocalModes::PENDIN
        );
        assert_eq!(actual.input_modes, original.input_modes);
        assert_eq!(actual.output_modes, original.output_modes);
    };

    let mut cli = attach(&host, &tty);
    let mut writer = pair.master.take_writer().unwrap();
    let reader = pair.master.try_clone_reader().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let read_line = |expected: &str| {
        fixture::wait_for(expected, || {
            rx.try_iter()
                .find(|line| line.rsplit('\r').next() == Some(expected))
        });
    };

    writer
        .write_all(b"printf 'shell=%s\\n' $$; stty size\r")
        .unwrap();
    let pid = fixture::wait_for("the attached shell PID", || {
        rx.try_iter()
            .find_map(|line| line.rsplit_once("shell=")?.1.parse::<u32>().ok())
    });

    let mut current = "27 91";
    read_line(current);

    for (grid, expected) in [
        (
            GridSize {
                columns: 132,
                rows: 43,
            },
            "43 132",
        ),
        (
            GridSize {
                columns: 650,
                rows: 350,
            },
            "300 600",
        ),
    ] {
        writeln!(
            writer,
            "echo ready $(stty size); while [ \"$(stty size)\" != '{expected}' ]; do sleep 0.05; done; stty size"
        )
        .unwrap();

        read_line(&format!("ready {current}"));
        pair.master.resize(size(grid)).unwrap();
        read_line(expected);
        current = expected;
    }

    let unexpected = host.path("after-detach");
    writer
        .write_all(format!("\x1dtouch {}\n", unexpected.display()).as_bytes())
        .unwrap();

    let status = cli.wait("Ctrl+] detaches the CLI");
    assert!(status.success());
    check_restored();

    let mut cli = attach(&host, &tty);
    let output = host.path("reattached");
    writeln!(writer, "echo $$ > {}", output.display()).unwrap();
    let resumed = fixture::wait_for("the reattached shell answers", || {
        fs::read_to_string(&output).ok()?.trim().parse::<u32>().ok()
    });
    assert_eq!(pid, resumed);
    assert!(!unexpected.exists());

    cli.stop();
    check_restored();
}
