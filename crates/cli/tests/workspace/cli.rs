use crate::fixture::{self, HOST, Host, Process};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

fn command_error(socket: &Path, command: &str) -> String {
    let mut child = Process(
        Command::new(HOST)
            .env("KADE_SOCKET", socket)
            .env("KADE_RESUME", "0")
            .arg(command)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let status = child.wait(command);
    assert!(!status.success(), "{command} succeeded");

    let mut error = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    error
}

#[test]
fn missing_workspace_explains_how_to_start_it() {
    let runtime = fixture::private_runtime();
    let socket = runtime.path().join("missing.sock");

    for command in ["terminals", "undo"] {
        let error = command_error(&socket, command);
        assert!(error.contains(socket.to_str().unwrap()), "{error}");
        assert!(error.contains("Run `kade host`"), "{error}");
    }
}

#[test]
fn host_preserves_a_regular_file_at_the_socket_path() {
    let runtime = fixture::private_runtime();
    let path = runtime.path().join("state.txt");
    fs::write(&path, "keep this data").unwrap();

    assert!(command_error(&path, "host").contains("is not a socket"));
    assert_eq!(fs::read_to_string(path).unwrap(), "keep this data");
}

#[test]
fn host_closes_only_its_own_listener() {
    use std::os::unix::net::{UnixListener, UnixStream};

    let runtime = fixture::private_runtime();
    let path = runtime.path().join("tty.sock");
    let original = UnixListener::bind(&path).unwrap();
    assert!(command_error(&path, "host").contains("already listening"));
    drop(original);

    let (mut host, socket) = fixture::spawn_host(runtime.path(), false);
    assert_eq!(socket, path);

    let staged = runtime.path().join("other.sock");
    let replacement = UnixListener::bind(&staged).unwrap();
    fs::rename(staged, &path).unwrap();
    host.stop();

    let mut client = UnixStream::connect(&path).unwrap();
    client.write_all(b"kept").unwrap();
    replacement.set_nonblocking(true).unwrap();
    let (mut server, _) = replacement.accept().unwrap();
    let mut bytes = [0; 4];
    server.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"kept");
}

#[test]
fn cli_connections_keep_the_same_live_shell() {
    let host = Host::new();

    let report_pid = |label: &str| {
        let command = format!("printf '\\nkade-%s pid=%s\\n' {label} \"$$\"");
        host.run(&["send", "--submit", "main", &command]);

        fixture::wait_for(label, || {
            let screen = host.run(&["capture", "main"]);
            let prefix = format!("kade-{label} pid=");
            screen
                .lines()
                .find_map(|line| line.strip_prefix(&prefix)?.trim().parse::<u32>().ok())
        })
    };

    let first = report_pid("first");
    assert_eq!(report_pid("second"), first);
}

#[test]
fn cli_sends_piped_input_to_the_live_shell() {
    let host = Host::new();
    let pipe = |args: &[&str], input: &[u8]| {
        let mut child = host
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        child.stdin.take().unwrap().write_all(input).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };

    let output = |text: &str| {
        host.run(&["capture", "main", "--screen"])
            .lines()
            .any(|line| line == text)
    };

    pipe(&["send", "--submit", "main"], b"echo kade-piped-input\n");
    fixture::wait_for("piped command output", || {
        output("kade-piped-input").then_some(())
    });

    pipe(&["send", "main"], b"echo kade-literal-input");
    assert!(!output("kade-literal-input"));

    host.run(&["send", "--submit", "main", ""]);
    fixture::wait_for("submitted input output", || {
        output("kade-literal-input").then_some(())
    });
}
