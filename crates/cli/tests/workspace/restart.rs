use crate::fixture;
use crate::tabs::adopt_main;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use kade_client::api::window_id;
use kade_protocol::frame;
use kade_protocol::terminal::AttachMode;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs as unix;
use std::path::{Path, PathBuf};
use std::process::Command;

#[test]
fn a_layout_checkpoint_does_not_restart_a_completed_program_after_a_crash() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    fs::create_dir_all(&config).unwrap();

    let cat = Command::new("/bin/sh")
        .args(["-c", "command -v cat"])
        .output()
        .unwrap();
    assert!(cat.status.success());
    let cat = fs::canonicalize(String::from_utf8(cat.stdout).unwrap().trim()).unwrap();

    fs::write(
        config.join("resume-rules.json"),
        json!([{
            "program": cat,
            "resume": ["/bin/sh", "-c", format!("touch '{}/repeated'; exec /bin/sh", runtime.path().display())],
        }])
        .to_string(),
    )
    .unwrap();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(
        &socket,
        &[
            "send",
            "--submit",
            "main",
            &format!(
                "cd '{}' && cat > result; touch finished",
                runtime.path().display()
            ),
        ],
    );
    fixture::run(&socket, &["send", "--submit", "main", "running"]);
    fixture::wait_for("cat is reading the terminal", || {
        (fs::read_to_string(runtime.path().join("result")).ok()? == "running\n").then_some(())
    });

    fixture::run(&socket, &["block", "rename", "main", "Renamed"]);
    fixture::run(&socket, &["send", "main", "\x04"]);
    fixture::wait_for("the program has exited", || {
        runtime.path().join("finished").exists().then_some(())
    });
    host.crash();

    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    fixture::run(
        &socket,
        &[
            "send",
            "--submit",
            "main",
            &format!("touch '{}/ready'", runtime.path().display()),
        ],
    );
    fixture::wait_for("a new shell accepts input", || {
        runtime.path().join("ready").exists().then_some(())
    });

    assert!(!runtime.path().join("repeated").exists());
}

fn sleep_command() -> PathBuf {
    let sleep = Command::new("/bin/sh")
        .args(["-c", "command -v sleep"])
        .output()
        .unwrap();
    assert!(sleep.status.success());
    PathBuf::from(String::from_utf8(sleep.stdout).unwrap().trim())
}

#[cfg(target_os = "linux")]
fn foreground_program(shell: u32) -> Option<PathBuf> {
    let stat = fs::read_to_string(format!("/proc/{shell}/stat")).ok()?;
    let group = stat.rsplit_once(')')?.1.split_whitespace().nth(5)?;
    fs::read_link(format!("/proc/{group}/exe")).ok()
}

#[cfg(target_os = "macos")]
fn foreground_program(shell: u32) -> Option<PathBuf> {
    let ps = |column: &str, pid: &str| {
        let output = Command::new("ps").args(["-o", column, "-p", pid]).output();
        String::from_utf8(output.ok()?.stdout).ok()
    };
    let group = ps("tpgid=", &shell.to_string())?;
    let command = ps("args=", group.trim())?;
    Path::new(command.split_whitespace().next()?)
        .canonicalize()
        .ok()
}

fn start_sleep(socket: &Path, project: &Path, sleep: &Path) {
    let image = fs::canonicalize(sleep).unwrap();
    let rows = fixture::run(socket, &["terminals"]);
    let pid = rows
        .lines()
        .find_map(|row| row.strip_prefix("main\t"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse::<u32>()
        .unwrap();

    fixture::run(
        socket,
        &[
            "send",
            "--submit",
            "main",
            &format!(
                "cd '{}' && exec '{}' 90",
                project.display(),
                sleep.display()
            ),
        ],
    );

    fixture::wait_for("configured program is in the foreground", || {
        (foreground_program(pid)? == image).then_some(())
    });
}

#[test]
fn an_opt_in_rule_resumes_a_foreground_program_without_an_osc_report() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    let project = runtime.path().join("project");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir(&project).unwrap();

    let marker = runtime.path().join("resumed-by-rule");
    let sleep = sleep_command();
    let rule = config.join("resume-rules.json");
    fs::write(&rule, json!([{
        "program": sleep,
        "resume": ["/bin/sh", "-c", format!("pwd > '{}'; exec '{}' 90", marker.display(), sleep.display())],
    }]).to_string()).unwrap();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    start_sleep(&socket, &project, &sleep);
    host.stop();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let resumed_cwd = fixture::wait_for("configured resume command runs", || {
        let cwd = fs::read_to_string(&marker).ok()?;
        (!cwd.trim().is_empty()).then_some(cwd)
    });
    assert_eq!(resumed_cwd.trim(), project.to_str().unwrap());

    let rows = fixture::run(&socket, &["terminals"]);
    assert!(
        rows.lines().any(|row| row.starts_with("main\t")),
        "Restored terminal list: {rows:?}"
    );

    host.stop();
    fs::remove_file(rule).unwrap();
    fs::remove_file(&marker).unwrap();

    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let shell_ready = runtime.path().join("fresh-shell");
    fixture::run(
        &socket,
        &[
            "send",
            "--submit",
            "main",
            &format!("touch '{}'", shell_ready.display()),
        ],
    );
    fixture::wait_for(
        "default shell accepts input after the rule is removed",
        || shell_ready.exists().then_some(()),
    );
    assert!(!marker.exists());
    host.stop();
}

fn hint_count(db: &rusqlite::Connection, socket: &Path) -> u32 {
    db.query_row(
        "SELECT count(*) FROM workspace_hints WHERE socket = ?1",
        [socket.as_os_str().as_bytes()],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn a_signed_restart_hint_keeps_its_executable_when_path_changes_and_runs_once() {
    use std::os::unix::fs::PermissionsExt as _;

    if Command::new("id").arg("-u").output().unwrap().stdout == b"0\n" {
        return;
    }

    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let reporter = root.join("report");
    let executable = "kade-resume-fixture";
    let first = root.join("original");
    let second = root.join("other-bin");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    unix::symlink("/bin/sh", first.join(executable)).unwrap();
    fixture::write_executable(
        &second.join(executable),
        "#!/bin/sh\necho wrong > resumed\n",
    );

    let start = |bin: &Path| {
        let search = fixture::search_path(&[bin]);
        fixture::spawn_host_with_path(root, &socket, &reporter, true, Some(&search))
    };

    let args = ["literal with space", "quoted ' and $ sign", ""];
    let resume = "printf '%s\\0' \"$@\" > resumed.part; mv resumed.part resumed; exec sleep 90";
    let encoded = [executable, "-c", resume, "resume-fixture"]
        .into_iter()
        .chain(args)
        .map(|arg| STANDARD.encode(arg))
        .collect::<Vec<_>>()
        .join(",");
    let cwd = STANDARD.encode(root.as_os_str().as_bytes());

    let script = format!(
        "#!/bin/sh\n\
         cd '{}' || exit\n\
         if [ ! -f stage ]; then\n\
         while [ ! -f report-now ]; do sleep .03; done\n\
         : > stage\n\
         body=\"pid=$$:time=$(date +%s):argv={encoded}:cwd={cwd}\"\n\
         mac=$(printf '%s:%s' \"$body\" \"$OSC7577_TOKEN\" | sha256sum)\n\
         printf '\\033]7577;%s:mac=%s\\007' \"$body\" \"${{mac%% *}}\"\n\
         printf '\\033]7501;state=blocked:kind=question\\007ready'\n\
         fi\n\
         sleep 90\n",
        root.display()
    );
    fixture::write_executable(&reporter, &script);

    let mut host = start(&first);
    let mut pane = fixture::attach_stream(&socket, AttachMode::Active, "main");
    while frame::read_frame(&mut pane).unwrap().0 != b'd' {}

    fs::write(root.join("report-now"), []).unwrap();

    loop {
        let (op, bytes) = frame::read_frame(&mut pane).unwrap();
        if op == b'o' {
            assert!(!String::from_utf8_lossy(&bytes).contains("mac="));
        }

        if op == b'm' && bytes != b"{}" {
            let status: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(status["state"], "blocked");
            assert_eq!(status["kind"], "question");
            break;
        }
    }

    let db = rusqlite::Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    let marker = root.join("resumed");
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    let other_socket = other.join("tty.sock");
    let mut other_host = fixture::spawn_host_at(root, &other_socket, Path::new("/bin/sh"), true);

    assert_eq!(fixture::pane_names(&other_socket), ["main"]);
    assert_eq!(hint_count(&db, &socket), 1);
    assert!(!marker.exists());

    other_host.stop();
    host.stop();

    let mut host = start(&second);
    let restored = fixture::wait_for("resumed command wrote its arguments", || {
        fs::read(&marker).ok()
    });

    let mut expected = args.join("\0");
    expected.push('\0');
    assert_eq!(restored, expected.as_bytes());

    host.crash();
    fs::remove_file(&marker).unwrap();

    let mut host = start(&second);
    assert_eq!(hint_count(&db, &socket), 0);
    host.stop();
    assert!(!marker.exists());
}
