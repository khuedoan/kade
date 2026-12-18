#![doc = "Exercise host lifecycle commands with private workspaces and mock service managers."]

use anyhow::{Context as _, Result, ensure};
use kade_client::api;
use rusqlite::Connection;
use rustix::process;
use serde_json::Value;
use std::io::Write as _;
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use std::{fs, thread};
use tempfile::TempDir;

struct Home {
    root: TempDir,
}

impl Home {
    fn supports_persistence() -> bool {
        !process::getuid().is_root()
            && process::getuid() == process::geteuid()
            && process::getgid() == process::getegid()
    }

    fn try_new() -> Result<Self> {
        let root = tempfile::Builder::new()
            .prefix("kade-lifecycle-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(Path::new("/tmp").canonicalize()?)?;
        fs::create_dir(root.path().join("tools"))?;
        Ok(Self { root })
    }

    fn path(&self, suffix: &str) -> PathBuf {
        self.root.path().join(suffix)
    }

    fn socket(&self) -> PathBuf {
        self.path("runtime/kade/tty.sock")
    }

    fn cli(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kade"));
        command
            .env("HOME", self.root.path())
            .env("PATH", self.path("tools"))
            .env("MOCK_LOG", self.path("calls"))
            .env("MOCK_JOB", self.path("job"))
            .env("MOCK_REMOTE_LOG", self.path("remote"))
            .env("MOCK_REMOTE_OS", "Linux")
            .env("MOCK_FRAGMENT", "")
            .env("MOCK_DISABLE_FAIL", "0")
            .env("MOCK_RESTART_FAIL", "0")
            .env("MOCK_LINGER_FAIL", "0")
            .env("XDG_RUNTIME_DIR", self.path("runtime"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("SHELL", "/bin/sh")
            .env_remove("KADE_SERVER")
            .env_remove("KADE_SOCKET")
            .env_remove("KADE_RESUME")
            .env_remove("KADE_BLOCK")
            .stdin(Stdio::null());
        command
    }

    fn call(&self, args: &[&str]) -> Result<String> {
        success(self.cli().args(args).output()?)
    }

    fn tool(&self, name: &str, script: &str) -> Result<()> {
        let path = self.path(&format!("tools/{name}"));
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n"))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn status(&self) -> Result<Value> {
        Ok(serde_json::from_str(&self.call(&["server", "status"])?)?)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if self.socket().exists() {
            let _result = self.cli().args(["server", "stop"]).output();
        }
    }
}

fn success(output: Output) -> Result<String> {
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn rejected(output: &Output, message: &str) {
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "command unexpectedly succeeded");
    assert!(error.contains(message), "unexpected error: {error}");
}

#[test]
fn detached_start_is_idempotent_and_stop_restores_the_workspace() -> Result<()> {
    let home = Home::try_new()?;
    let pending = home
        .cli()
        .args(["server", "start"])
        .stdout(Stdio::piped())
        .spawn()?;
    home.call(&["server", "start"])?;
    success(pending.wait_with_output()?)?;
    let epoch = home.status()?["epoch"].clone();
    let before = home.call(&["session", "list"])?;
    assert!(home.call(&["server", "start"])?.contains("already running"));
    assert_eq!(home.status()?["epoch"], epoch);

    rejected(
        &home.cli().args(["server", "stop", "--if-idle"]).output()?,
        "connected clients",
    );
    rejected(
        &home
            .cli()
            .env("KADE_SOCKET", home.socket().with_file_name("other.sock"))
            .args(["server", "stop"])
            .output()?,
        "does not own the selected workspace",
    );

    let mut stream = UnixStream::connect(home.socket())?;
    stream.write_all(
        br#"{"Stop":{"socket_name":[116,116,121,46,115,111,99,107],"if_idle":false}}"#,
    )?;
    stream.shutdown(Shutdown::Write)?;
    assert_eq!(
        home.status()?["epoch"],
        epoch,
        "workspace clients cannot stop the host"
    );

    home.call(&["server", "stop"])?;
    assert_eq!(home.status()?["state"], "offline");
    assert!(home.call(&["server", "stop"])?.contains("already stopped"));

    home.call(&["server", "start"])?;
    assert_ne!(home.status()?["epoch"], epoch);
    if Home::supports_persistence() {
        assert_eq!(home.call(&["session", "list"])?, before);
    }
    Ok(())
}

#[test]
fn a_failed_shutdown_save_leaves_the_host_running() -> Result<()> {
    if !Home::supports_persistence() {
        return Ok(());
    }

    let home = Home::try_new()?;
    home.call(&["server", "start"])?;
    let epoch = home.status()?["epoch"].clone();
    let database = Connection::open(home.path("state/kade/resume.sqlite3"))?;
    database.execute_batch(
        "CREATE TRIGGER fail_save BEFORE INSERT ON workspaces
         BEGIN SELECT RAISE(ABORT, 'save failure'); END;",
    )?;
    rejected(
        &home.cli().args(["server", "stop"]).output()?,
        "could not save",
    );
    assert_eq!(home.status()?["epoch"], epoch);
    database.execute_batch("DROP TRIGGER fail_save;")?;

    home.call(&["server", "stop"])?;
    assert_eq!(home.status()?["state"], "offline");
    Ok(())
}

#[test]
fn a_foreground_host_stops_only_after_the_idle_client_disconnects() -> Result<()> {
    let home = Home::try_new()?;
    fs::create_dir_all(home.path("config/kade"))?;
    fs::write(
        home.path("config/kade/config.lua"),
        "return {workspace={undo_seconds=0}}",
    )?;
    let mut host = home.cli().arg("host").spawn()?;
    let result = (|| {
        let deadline = Instant::now() + Duration::from_secs(10);
        let client = loop {
            if let Ok(stream) = UnixStream::connect(home.socket()) {
                break stream;
            }
            ensure!(host.try_wait()?.is_none(), "The Kade host exited");
            ensure!(Instant::now() < deadline, "The host did not start");
            thread::sleep(Duration::from_millis(20));
        };
        client.set_read_timeout(Some(Duration::from_secs(3)))?;
        api::probe(&mut &client, &mut &client)?;

        let session: Value = serde_json::from_str(&home.call(&["session", "list"])?)?;
        let id = session["id"].as_str().context("missing session id")?;
        home.call(&["session", "close", id])?;
        assert_eq!(home.call(&["session", "list"])?, "");
        rejected(
            &home.cli().args(["server", "stop", "--if-idle"]).output()?,
            "connected clients",
        );
        client.shutdown(Shutdown::Both)?;
        drop(client);

        loop {
            let output = home.cli().args(["server", "stop", "--if-idle"]).output()?;
            if output.status.success() {
                break;
            }
            ensure!(Instant::now() < deadline, "The host did not stop");
            thread::sleep(Duration::from_millis(20));
        }
        Ok::<_, anyhow::Error>(())
    })();
    if result.is_err() {
        let _result = home.cli().args(["server", "stop"]).output();
    }
    result?;
    assert!(host.wait()?.success());
    Ok(())
}

#[test]
fn ssh_requires_confirmation_and_a_linux_target() -> Result<()> {
    let home = Home::try_new()?;
    home.tool(
        "ssh",
        r#"
        printf '%s\n' "$@" >> "$MOCK_LOG"
        for remote do :; done
        exec /bin/sh -c "$remote"
    "#,
    )?;
    home.tool("uname", r#"printf '%s\n' "$MOCK_REMOTE_OS""#)?;
    home.tool("systemctl", "exit 1")?;
    home.tool("kade", r#"printf '%s\n' "$*" >> "$MOCK_REMOTE_LOG""#)?;

    let endpoint = "ssh://alice@[2001:db8::1]:2222";
    rejected(
        &home.cli().args(["server", "install", endpoint]).output()?,
        "--yes",
    );
    rejected(
        &home
            .cli()
            .args(["server", "install", "--yes", "ssh://host/path"])
            .output()?,
        "Enter an SSH host",
    );
    rejected(
        &home.cli().args(["server", "install", "--yes"]).output()?,
        "required",
    );
    assert!(!home.path("calls").exists());

    home.call(&["server", "install", endpoint, "--yes", "--user"])?;
    home.call(&["server", "uninstall", endpoint, "--yes"])?;
    assert_eq!(
        fs::read_to_string(home.path("remote"))?,
        "server install --user\nserver uninstall\n"
    );
    let calls = fs::read_to_string(home.path("calls"))?;
    assert!(calls.contains(&format!("--\n{endpoint}\n")));
    assert!(calls.contains("ClearAllForwardings=yes\n"));
    assert!(calls.contains("ForwardAgent=no\n"));
    rejected(
        &home
            .cli()
            .env("MOCK_REMOTE_OS", "Darwin")
            .args(["server", "install", endpoint, "--yes"])
            .output()?,
        "Remote service setup requires Linux",
    );
    assert_eq!(fs::read_to_string(home.path("remote"))?.lines().count(), 2);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn launchd_install_registers_a_login_job_and_removes_only_the_owned_agent() -> Result<()> {
    let home = Home::try_new()?;
    home.tool(
        "launchctl",
        r#"
        printf '%s\n' "$*" >> "$MOCK_LOG"
        case "$1 $2" in
            print\ */com.khuedoan.kade.workspace)
                test -f "$MOCK_JOB"
                printf '  path = %s\n' "$(/bin/cat "$MOCK_JOB")"
                ;;
            bootstrap\ *) printf '%s\n' "$3" > "$MOCK_JOB" ;;
            bootout\ *) /bin/rm "$MOCK_JOB" ;;
        esac
    "#,
    )?;
    let agent = home.path("Library/LaunchAgents/com.khuedoan.kade.workspace.plist");

    home.call(&["server", "install"])?;
    success(
        Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&agent)
            .output()?,
    )?;
    let plist = fs::read_to_string(&agent)?;
    assert!(plist.contains("<string>host</string>"));
    assert!(plist.contains("<key>RunAtLoad</key><true/>"));
    assert!(plist.contains("runtime/kade/tty.sock"));
    let report: Value =
        serde_json::from_str(&home.call(&["server", "install", "--json", "--user"])?)?;
    assert_eq!(
        report,
        serde_json::json!({
            "status": "installed",
            "target": "local",
            "manager": "launchd",
            "method": "local",
            "startup_requested": "at_sign_in",
            "completed": ["install_startup"],
            "warnings": [],
        })
    );
    assert_eq!(fs::read_to_string(&agent)?, plist);
    assert_eq!(
        fs::read_to_string(home.path("calls"))?
            .matches("bootstrap gui/")
            .count(),
        1
    );

    home.call(&["server", "uninstall"])?;
    assert!(!agent.exists());
    assert!(!home.path("job").exists());
    home.call(&["server", "uninstall"])?;

    fs::write(&agent, "custom")?;
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o600))?;
    let calls = fs::read_to_string(home.path("calls"))?;
    rejected(
        &home.cli().args(["server", "install"]).output()?,
        "did not create it",
    );
    rejected(
        &home.cli().args(["server", "uninstall"]).output()?,
        "did not create it",
    );
    let result = home.cli().args(["server", "install", "--json"]).output()?;
    assert!(!result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(report["status"], "failed");
    assert_eq!(report["stage"], "install_startup");
    assert_eq!(report["completed"], serde_json::json!([]));
    assert_eq!(fs::read_to_string(&agent)?, "custom");
    assert_eq!(fs::read_to_string(home.path("calls"))?, calls);
    Ok(())
}
