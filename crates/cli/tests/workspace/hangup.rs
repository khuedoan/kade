use crate::fixture::{self, Host, wait_for};
use crate::support::{accept, expect_eof, listen};
use crate::undo::set_undo_period;
use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::window::WindowView;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;

const JOB: &str = r#"
    use IO::Socket::UNIX;
    use POSIX;
    my $name = shift;
    if ($name eq "independent") { defined POSIX::setsid() or die $! }
    if ($name eq "stubborn") { $SIG{HUP} = "IGNORE" }
    my $socket = IO::Socket::UNIX->new(Peer => "$ENV{HOME}/$name") or die $!;
    while (<$socket>) { print $socket $_ }
"#;

fn check_job(job: &mut UnixStream) {
    job.write_all(b"ping\n").unwrap();
    let mut reply = [0; 5];
    job.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"ping\n");
}

#[test]
fn closing_a_tab_saves_shell_history_and_ends_jobs_only_after_undo() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    set_undo_period(root, 2);
    let shell = root.join("shell");
    fixture::write_executable(&shell, "#!/bin/sh\nexec bash --noprofile --norc -i\n");
    let socket = root.join("tty.sock");
    let _host = fixture::spawn_host_at(root, &socket, &shell, false);
    let tab: WindowView = fixture::json(&socket, &["window", "new", "--label", "work"]);
    let id = tab.id.to_string();
    let close = || fixture::run(&socket, &["window", "close", &id]);
    let send = |line| fixture::run(&socket, &["send", "--submit", "work", line]);

    let history = root.join("history");
    let listener = listen(&root.join("background"));
    fs::write(root.join("job.pl"), JOB).unwrap();
    send("HISTFILE=$HOME/history; HISTSIZE=100; HISTFILESIZE=100; unset HISTIGNORE HISTCONTROL");
    send("echo remember-this-command");
    send(r#"perl "$HOME/job.pl" background &"#);
    let mut job = accept(&listener);

    close();
    let restored: RestoreReceipt = fixture::json(&socket, &["undo"]);
    assert_eq!(restored.windows, [tab]);
    send("echo after-undo");
    check_job(&mut job);
    assert!(!history.exists());

    close();
    check_job(&mut job);
    wait_for("shell history after the Undo period", || {
        fs::read_to_string(&history).ok().filter(|text| {
            text.contains("echo remember-this-command") && text.contains("echo after-undo")
        })
    });
    expect_eof(&mut job);
}

#[test]
fn closing_a_command_stops_its_group_even_when_the_leader_exits_first() {
    let runtime = fixture::private_runtime();
    set_undo_period(runtime.path(), 0);
    let host = Host::start(runtime);
    let stubborn = listen(&host.path("stubborn"));
    let independent = listen(&host.path("independent"));
    fs::write(host.path("job.pl"), JOB).unwrap();
    let script = r#"
        trap 'head -c 131072 /dev/zero; echo hup > "$HOME/hup"; exit' HUP
        perl "$HOME/job.pl" stubborn &
        perl "$HOME/job.pl" independent &
        wait
    "#;
    let tab: WindowView = host.json(&["window", "new", "--", "/bin/sh", "-c", script]);
    let mut job = accept(&stubborn);
    let mut detached = accept(&independent);

    host.run(&["window", "close", &tab.id.to_string()]);
    wait_for("command to handle the hangup", || {
        host.path("hup").exists().then_some(())
    });
    expect_eof(&mut job);
    check_job(&mut detached);
}
