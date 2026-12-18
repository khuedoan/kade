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

#[cfg(target_os = "linux")]
fn mock_systemd(home: &Home) -> Result<()> {
    home.tool(
        "systemctl",
        r#"
        printf 'systemctl %s\n' "$*" >> "$MOCK_LOG"
        case "$2" in
            show)
                case "$*" in
                    *kade-workspace-publisher.service)
                        printf 'Id=kade-workspace-publisher.service\nFragmentPath=%s\nDropInPaths=\n' "$MOCK_FRAGMENT"
                        ;;
                    *) printf '%s\n' "$MOCK_FRAGMENT" ;;
                esac
                ;;
            disable) test "$MOCK_DISABLE_FAIL" = 0 ;;
            restart) test "$MOCK_RESTART_FAIL" = 0 ;;
        esac
    "#,
    )?;
    home.tool(
        "loginctl",
        r#"
        printf 'loginctl %s\n' "$*" >> "$MOCK_LOG"
        test "$MOCK_LINGER_FAIL" = 0
        "#,
    )
}

#[cfg(target_os = "linux")]
#[test]
fn systemd_enables_user_startup_and_can_retry_a_failed_uninstall() -> Result<()> {
    let home = Home::try_new()?;
    mock_systemd(&home)?;
    let unit = home.path("config/systemd/user/kade-workspace.service");
    let publisher = home.path("config/systemd/user/kade-workspace-publisher.service");

    home.call(&["server", "install", "--user"])?;
    let service = fs::read_to_string(&unit)?;
    assert!(service.contains("ExecStart=:\""));
    assert!(service.contains("/kade\" host"));
    assert!(service.contains("Restart=on-failure"));
    assert!(service.contains("KillMode=mixed"));
    let calls = fs::read_to_string(home.path("calls"))?;
    assert!(calls.contains("systemctl --user enable --now kade-workspace.service"));
    assert!(!calls.contains("loginctl"));

    let result = home
        .cli()
        .env("MOCK_LINGER_FAIL", "1")
        .args(["server", "install", "--json"])
        .output()?;
    let report: Value = serde_json::from_str(&success(result)?)?;
    assert_eq!(report["status"], "installed");
    assert_eq!(report["manager"], "systemd");
    assert_eq!(
        report["warnings"],
        serde_json::json!(["account_lingering_unavailable"])
    );
    assert_eq!(fs::read_to_string(&unit)?, service);
    assert!(fs::read_to_string(home.path("calls"))?.contains("loginctl enable-linger"));
    assert!(!publisher.exists());

    let enable = ["server", "install-stage", "publisher"];
    home.call(&enable)?;
    let publication = fs::read_to_string(&publisher)?;
    assert!(publication.contains("Type=notify"));
    assert!(publication.contains("PartOf=kade-workspace.service"));
    assert!(publication.contains("WantedBy=kade-workspace.service"));
    assert!(publication.contains(" peer publisher --service-port "));
    home.call(&["server", "install", "--enable-workspace-publisher"])?;
    assert_eq!(fs::read_to_string(&publisher)?, publication);
    let calls = fs::read_to_string(home.path("calls"))?;
    assert!(calls.contains("systemctl --user enable --now kade-workspace-publisher.service"));
    assert!(!calls.contains("systemctl --user restart"));

    rejected(
        &home
            .cli()
            .env("MOCK_DISABLE_FAIL", "1")
            .args(["server", "uninstall"])
            .output()?,
        "systemctl failed",
    );
    assert_eq!(fs::read_to_string(&unit)?, service);
    assert_eq!(fs::read_to_string(&publisher)?, publication);
    home.call(&["server", "uninstall"])?;
    assert!(!unit.exists());
    assert!(!publisher.exists());
    home.call(&["server", "uninstall"])?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn systemd_keeps_custom_workspace_and_publisher_units() -> Result<()> {
    let home = Home::try_new()?;
    mock_systemd(&home)?;
    let unit = home.path("config/systemd/user/kade-workspace.service");
    let publisher = home.path("config/systemd/user/kade-workspace-publisher.service");
    home.call(&["server", "install", "--user"])?;
    fs::write(&publisher, "custom publisher")?;
    fs::set_permissions(&publisher, fs::Permissions::from_mode(0o600))?;
    rejected(
        &home
            .cli()
            .args(["server", "install-stage", "publisher"])
            .output()?,
        "did not create it",
    );
    let calls = fs::read_to_string(home.path("calls"))?.len();
    home.call(&["server", "uninstall"])?;
    assert!(!unit.exists());
    assert_eq!(fs::read_to_string(&publisher)?, "custom publisher");
    assert!(!fs::read_to_string(home.path("calls"))?[calls..].contains("kade-workspace-publisher"));

    fs::write(&unit, "custom")?;
    fs::set_permissions(&unit, fs::Permissions::from_mode(0o600))?;
    let calls = fs::read_to_string(home.path("calls"))?;
    rejected(
        &home.cli().args(["server", "install"]).output()?,
        "did not create it",
    );
    rejected(
        &home.cli().args(["server", "uninstall"]).output()?,
        "did not create it",
    );
    assert_eq!(fs::read_to_string(&unit)?, "custom");
    assert_eq!(fs::read_to_string(home.path("calls"))?, calls);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn systemd_preserves_the_granted_scope_on_a_repeat_install() -> Result<()> {
    let home = Home::try_new()?;
    mock_systemd(&home)?;
    let publisher = home.path("config/systemd/user/kade-workspace-publisher.service");
    let root = home.path("project");
    fs::create_dir(&root)?;
    let path = root.to_str().context("UTF-8 test path")?;
    let enable = ["server", "install-stage", "publisher"];
    home.call(&["server", "install", "--user"])?;
    for flag in ["--write-tree", "--write-group-tree"] {
        home.call(&["server", "install-stage", "publisher", flag, path])?;
        let installed = fs::read_to_string(&publisher)?;
        assert!(installed.contains(&format!("\"{flag}={path}\"")));
        home.call(&enable)?;
        assert_eq!(fs::read_to_string(&publisher)?, installed);
    }
    rejected(
        &home
            .cli()
            .args(["peer", "publisher", "--write-tree", path])
            .output()?,
        "--service-port",
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn systemd_publisher_retries_and_removes_named_upload_grants() -> Result<()> {
    let home = Home::try_new()?;
    mock_systemd(&home)?;
    let publisher = home.path("config/systemd/user/kade-workspace-publisher.service");
    let enable = ["server", "install-stage", "publisher"];
    home.call(&["server", "install", "--user"])?;
    home.call(&enable)?;
    let publication = fs::read_to_string(&publisher)?;
    let inbox = home.path("incoming %h ' \"");
    fs::create_dir(&inbox)?;
    fs::set_permissions(&inbox, fs::Permissions::from_mode(0o700))?;
    let inbox = inbox.to_str().context("UTF-8 test path")?;
    let install_grant = ["server", "install-stage", "publisher", "--write-dir", inbox];
    rejected(
        &home
            .cli()
            .env("MOCK_RESTART_FAIL", "1")
            .args(install_grant)
            .output()?,
        "Cannot start the Kade publisher service",
    );
    let granted = fs::read_to_string(&publisher)?;
    assert!(granted.contains(&format!(
        "\"--write-dir={}\"",
        inbox.replace('%', "%%").replace('"', "\\\"")
    )));
    let calls = fs::read_to_string(home.path("calls"))?.len();
    home.call(&install_grant)?;
    assert!(
        fs::read_to_string(home.path("calls"))?[calls..]
            .contains("systemctl --user restart kade-workspace-publisher.service")
    );
    assert_eq!(fs::read_to_string(&publisher)?, granted);
    home.call(&enable)?;
    assert_eq!(fs::read_to_string(&publisher)?, granted);

    for flag in ["--write-dir", "--write-tree", "--write-group-tree"] {
        let rejected_grant = home
            .cli()
            .args(enable)
            .arg(flag)
            .arg(home.path("missing"))
            .output()?;
        rejected(&rejected_grant, flag);
        assert!(String::from_utf8_lossy(&rejected_grant.stderr).contains("missing"));
        assert_eq!(fs::read_to_string(&publisher)?, granted);
    }
    home.call(&["server", "install-stage", "publisher", "--clear-write-dirs"])?;
    assert_eq!(fs::read_to_string(&publisher)?, publication);

    home.call(&install_grant)?;
    home.call(&["server", "uninstall"])?;
    assert!(!publisher.exists());
    assert!(Path::new(inbox).is_dir());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn internal_install_stages_reject_options_for_other_operations() -> Result<()> {
    let home = Home::try_new()?;
    let digest = "a".repeat(64);
    for args in [
        vec!["install", "--enable-workspace-publisher", "--json"],
        vec!["install-stage", "publisher", "--user"],
        vec!["install-stage", "replace", &digest, "--clear-write-dirs"],
        vec!["install-stage", "signed", "fresh", "ssh://host"],
    ] {
        rejected(
            &home.cli().arg("server").args(args).output()?,
            "unexpected argument",
        );
    }
    for args in [
        vec!["install", "--user", "--replace-upload", &digest],
        vec!["install", "--install-signed-upload", "fresh"],
    ] {
        rejected(
            &home.cli().arg("server").args(args).output()?,
            "Run the upgrade with server install over SSH",
        );
    }
    let help = home.call(&["server", "--help"])?;
    assert!(!help.contains("install-stage"));
    assert!(!home.path("calls").exists());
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
