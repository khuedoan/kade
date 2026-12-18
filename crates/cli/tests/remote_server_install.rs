//! Exercise remote setup through the CLI and a disposable SSH account.

use anyhow::{Context as _, Result};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_transport::iroh::address;
use portable_pty::{PtySize, native_pty_system};
use serde_json::{Value, json};
use std::io::{self, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use std::{env, fs, iter};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
use tokio::process::{self, ChildStderr};
use tokio::time;

const URI: &str = "ssh://alice@[2001:db8::2]:2222";

struct Account {
    root: TempDir,
    home: PathBuf,
    artifact: PathBuf,
}

impl Account {
    fn try_new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("remote account ' ;$()");
        let artifact = root.path().join("trusted kade ' ;$().elf");
        fs::create_dir(&home)?;
        fs::create_dir(root.path().join("tools"))?;
        let account = Self {
            root,
            home,
            artifact,
        };
        fs::write(&account.artifact, elf(183))?;
        account.tool(
            "ssh",
            r#"
printf '%s\n' "$@" >> "$MOCK_SSH_LOG"
for remote do :; done
export HOME="$MOCK_HOME"
case "$remote" in
    *'peer bootstrap '*)
        if [ "$MOCK_BOOTSTRAP_SSH_FAILURE" = 1 ]; then
            printf 'private bootstrap stderr: token=not_for_scripts\n' >&2
            exit 255
        fi
        ;;
esac
remote=$(printf '%s\n' "$remote" | sed \
    -e 's/"\$staged" --version/"$MOCK_KADE" "$staged" --version/' \
    -e 's/"\$staged" api methods/"$MOCK_KADE" "$staged" api methods/' \
    -e 's/"\$staged" server install/"$MOCK_KADE" "$staged" server install/' \
    -e 's/if "\$binary" server install-stage/if "$MOCK_KADE" "$binary" server install-stage/' \
    -e 's/exec "\$binary" server/exec "$MOCK_KADE" "$binary" server/' \
    -e 's/exec "\$binary" peer/exec "$MOCK_KADE" "$binary" peer/')
if [ -n "$MOCK_REMOTE_PATH" ]; then
    export PATH="$MOCK_REMOTE_PATH"
fi
if [ "$MOCK_TRUNCATE" = 1 ]; then
    head -c 90 | /bin/sh -c "$remote"
elif [ "$MOCK_CORRUPT" = 1 ]; then
    { IFS= read -r header; printf '%s\n' "$header"; dd bs=1 count=1 of=/dev/null 2>/dev/null; printf '!'; cat; } |
        /bin/sh -c "$remote"
else
    exec /bin/sh -c "$remote"
fi
"#,
        )?;
        account.tool(
            "uname",
            r#"
case "$1" in
    -s) printf '%s\n' "$MOCK_OS" ;;
    -m) printf '%s\n' "$MOCK_ARCH" ;;
    *) exit 1 ;;
esac
"#,
        )?;
        account.tool("systemctl", r#"test "$MOCK_MANAGER" = 1"#)?;
        account.tool(
            "probe",
            r#"
binary=$(command -v "$1")
test -x "$binary"
case "$2" in
    --version) printf 'kade %s\n' "$MOCK_VERSION" ;;
    api) printf '{"operations":[],"protocol":%s}\n' "$MOCK_PROTOCOL" ;;
    server)
        if [ "$3 ${4:-}" = 'install-stage --help' ]; then
            test "$MOCK_STAGES" = 1
            exit
        fi
        printf '%s\n' "$@" >> "$MOCK_SERVICE_LOG"
        if [ "${4:-}" = --enable-workspace-publisher ] ||
            [ "$3 ${4:-}" = 'install-stage publisher' ]; then
            test "$MOCK_PUBLISHER" = 1
        fi
        printf 'private remote output: token=not_for_scripts\n'
        printf 'private remote stderr: token=not_for_scripts\n' >&2
        if [ -n "${MOCK_SERVICE_ERROR:-}" ]; then
            head -c 65536 /dev/zero >&2
            printf '\nError: %s\n' "$MOCK_SERVICE_ERROR" >&2
            exit 1
        fi
        test "$MOCK_SERVICE" = 1
        ;;
    peer)
        printf 'private bootstrap stderr: token=not_for_scripts\n' >&2
        test "$3" = bootstrap
        test "$4" = "$(cat "$MOCK_DEVICE")"
        printf '%s\n' "$binary" >> "$MOCK_BOOTSTRAP_LOG"
        cat "$MOCK_TICKET"
        ;;
    *) exit 1 ;;
esac
"#,
        )?;
        Ok(account)
    }

    fn tool(&self, name: &str, script: &str) -> Result<()> {
        let path = self.root.path().join("tools").join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}"))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn cli(&self) -> Result<Command> {
        let root = self.root.path();
        let path = env::var_os("PATH").unwrap_or_default();
        let paths = iter::once(root.join("tools"))
            .chain(env::split_paths(&path))
            .chain([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
        let mut command = Command::new(env!("CARGO_BIN_EXE_kade"));
        command
            .env("PATH", env::join_paths(paths)?)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("KADE_IDENTITY_FILE", root.join("client.key"))
            .env("MOCK_BOOTSTRAP_LOG", root.join("bootstrap.log"))
            .env("MOCK_TICKET", root.join("ticket"))
            .env("MOCK_BOOTSTRAP_SSH_FAILURE", "0")
            .env("MOCK_DEVICE", root.join("device"))
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env("MOCK_HOME", &self.home)
            .env("MOCK_REMOTE_PATH", "")
            .env("MOCK_SSH_LOG", root.join("ssh.log"))
            .env("MOCK_SERVICE_LOG", self.service_log())
            .env("MOCK_KADE", root.join("tools/probe"))
            .env("MOCK_OS", "Linux")
            .env("MOCK_ARCH", "aarch64")
            .env("MOCK_MANAGER", "1")
            .env("MOCK_VERSION", env!("CARGO_PKG_VERSION"))
            .env("MOCK_PROTOCOL", WORKSPACE_PROTOCOL.to_string())
            .env("MOCK_SERVICE", "1")
            .env_remove("MOCK_SERVICE_ERROR")
            .env("MOCK_PUBLISHER", "1")
            .env("MOCK_STAGES", "1")
            .env("MOCK_TRUNCATE", "0")
            .env("MOCK_CORRUPT", "0")
            .env_remove("KADE_SERVER")
            .env_remove("KADE_SOCKET");
        Ok(command)
    }

    fn install(&self) -> Result<Command> {
        let mut command = self.cli()?;
        command
            .args(["server", "install", URI, "--user", "--binary"])
            .arg(&self.artifact);
        Ok(command)
    }

    fn binary(&self) -> PathBuf {
        self.home.join(".kade-ssh/kade")
    }

    fn service_log(&self) -> PathBuf {
        self.root.path().join("service.log")
    }

    fn assert_clean_upload(&self, files: &[&str]) -> Result<()> {
        let directory = self.home.join(".kade-ssh");
        let mut names = if directory.exists() {
            directory
                .read_dir()?
                .map(|entry| Ok(entry?.file_name()))
                .collect::<io::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        names.sort();
        assert_eq!(names, files, "unexpected files in the upload directory");
        Ok(())
    }
}

fn elf(machine: u16) -> Vec<u8> {
    let mut image = vec![0; 64];
    image[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    image[16..18].copy_from_slice(&2u16.to_le_bytes());
    image[18..20].copy_from_slice(&machine.to_le_bytes());
    image.extend(0..=255);
    image
}

fn succeeded(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    stderr.into_owned()
}

fn rejected(output: &Output, reason: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{reason}");
    assert!(stderr.contains(reason), "{stderr}");
}

#[test]
fn installs_exact_bytes_at_the_path_used_by_the_service() -> Result<()> {
    let account = Account::try_new()?;
    let payload = fs::read(&account.artifact)?;
    let stderr = succeeded(&account.install()?.arg("--yes").output()?);
    assert!(stderr.contains(&format!("{URI}: Upload and verify")));
    assert!(stderr.contains(&format!("{URI}: Install and start")));
    assert_eq!(fs::read(account.binary())?, payload);
    assert_eq!(
        fs::metadata(account.binary())?.permissions().mode() & 0o777,
        0o700
    );

    succeeded(&account.install()?.arg("--yes").output()?);
    succeeded(
        &account
            .cli()?
            .args(["server", "uninstall", URI, "--yes"])
            .output()?,
    );
    succeeded(
        &account
            .cli()?
            .args(["server", "uninstall", URI, "--yes"])
            .output()?,
    );
    let installed = account.binary().display().to_string();
    let log = fs::read_to_string(account.service_log())?;
    let expected = [
        format!("{installed}\nserver\ninstall\n--user\n").repeat(2),
        format!("{installed}\nserver\nuninstall\n").repeat(2),
    ];
    assert_eq!(log, expected.concat());
    assert_eq!(fs::read(account.binary())?, payload);
    account.assert_clean_upload(&["kade"])
}

#[test]
fn reports_ssh_install_results_as_one_json_object() -> Result<()> {
    let account = Account::try_new()?;
    let refused = account.install()?.arg("--json").output()?;
    rejected(&refused, "Use --yes to confirm SSH service setup");
    assert!(!String::from_utf8_lossy(&refused.stderr).contains(URI));
    assert_eq!(
        serde_json::from_slice::<Value>(&refused.stdout)?,
        json!({
            "status": "refused",
            "stage": "upload_executable",
            "code": "confirmation_required",
            "target": "ssh",
            "manager": "systemd",
            "method": "upload",
            "startup_requested": "at_sign_in",
            "completed": ["read_executable"],
            "warnings": [],
        })
    );
    assert!(!account.root.path().join("ssh.log").exists());
    let invalid = account
        .install()?
        .env("KADE_SERVER", "Elsewhere")
        .arg("--json")
        .output()?;
    rejected(&invalid, "Use --server local");
    let report = serde_json::from_slice::<Value>(&invalid.stdout)?;
    assert_eq!(report["status"], "refused");
    assert_eq!(report["stage"], "validate");
    assert_eq!(report["code"], "validation_failed");
    assert_eq!(report["completed"], json!([]));
    assert!(!account.root.path().join("ssh.log").exists());

    let partial = account
        .install()?
        .env("MOCK_SERVICE", "0")
        .args(["--json", "--yes"])
        .output()?;
    rejected(&partial, "SSH service setup failed");
    let stderr = String::from_utf8_lossy(&partial.stderr);
    assert!(!stderr.contains(URI), "{stderr}");
    assert!(!stderr.contains("token=not_for_scripts"), "{stderr}");
    assert!(!String::from_utf8_lossy(&partial.stdout).contains("token=not_for_scripts"));
    let report = serde_json::from_slice::<Value>(&partial.stdout)?;
    assert_eq!(report["status"], "failed");
    assert_eq!(report["stage"], "install_startup");
    assert_eq!(
        (&report["code"], report.get("reason")),
        (&Value::from("operation_failed"), None),
        "an unknown diagnostic must use the stage fallback"
    );
    assert_eq!(
        report["completed"],
        json!(["read_executable", "upload_executable"])
    );
    assert_eq!(fs::read(account.binary())?, fs::read(&account.artifact)?);

    let repeated = account.install()?.args(["--json", "--yes"]).output()?;
    succeeded(&repeated);
    let report = serde_json::from_slice::<Value>(&repeated.stdout)?;
    assert_eq!(report["status"], "installed");
    assert_eq!(
        report["completed"],
        json!(["read_executable", "upload_executable", "install_startup"])
    );
    assert_eq!(report["warnings"], json!([]));

    let boot = account
        .cli()?
        .args(["server", "install", URI, "--json", "--yes"])
        .output()?;
    succeeded(&boot);
    let report = serde_json::from_slice::<Value>(&boot.stdout)?;
    assert_eq!(report["status"], "installed");
    assert_eq!(report["startup_requested"], "at_boot");
    assert_eq!(report["method"], "existing");
    assert_eq!(
        report["warnings"],
        json!(["remote_account_lingering_unverified"])
    );
    assert_eq!(report["completed"], json!(["install_startup"]));
    account.assert_clean_upload(&["kade"])
}

#[test]
fn diagnoses_local_ssh_install_errors_in_json_mode() -> Result<()> {
    let account = Account::try_new()?;
    if matches!(kade_release::Feed::packaged(), Ok(None)) {
        let output = account
            .cli()?
            .args([
                "server",
                "install",
                URI,
                "--channel",
                "stable",
                "--yes",
                "--json",
            ])
            .output()?;
        rejected(&output, "This package has no signed release feed");
        let report: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(report["status"], "failed");
        assert_eq!(report["stage"], "inspect_release");
        assert_eq!(report["code"], "operation_failed");
        assert_eq!(report["completed"], json!([]));
    }

    fs::write(&account.artifact, b"not a linux elf")?;
    let output = account.install()?.args(["--yes", "--json"]).output()?;
    rejected(&output, "Expected a 64-bit Linux ELF executable");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["status"], "refused");
    assert_eq!(report["stage"], "read_executable");
    assert_eq!(report["code"], "validation_failed");
    assert_eq!(report["completed"], json!([]));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("trusted kade"));

    fs::remove_file(&account.artifact)?;
    let output = account.install()?.args(["--yes", "--json"]).output()?;
    rejected(&output, "Cannot read the local Kade executable");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["status"], "refused");
    assert_eq!(report["stage"], "read_executable");
    assert_eq!(report["code"], "validation_failed");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("trusted kade"));

    for args in [
        &["--write-dir", "/home/alice/private-incoming"][..],
        &["--clear-write-dirs"],
    ] {
        let output = account
            .cli()?
            .args(["server", "install", URI, "--yes", "--json"])
            .args(args)
            .output()?;
        rejected(
            &output,
            "Use --label with --write-dir or --clear-write-dirs",
        );
        let report: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(report["status"], "refused");
        assert_eq!(report["stage"], "validate");
        assert_eq!(report["code"], "validation_failed");
        assert_eq!(report["completed"], json!([]));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-incoming"));
    }
    assert!(!account.root.path().join("ssh.log").exists());
    Ok(())
}

fn check_remote_failure(
    output: &Output,
    stage: &str,
    completed: &[&str],
    reason: &str,
    diagnostic: &str,
) -> Result<()> {
    rejected(output, diagnostic);
    let report = serde_json::from_slice::<Value>(&output.stdout)?;
    assert_eq!(report["status"], "failed", "{report}");
    assert_eq!(report["stage"], stage, "wrong failure stage in {report}");
    assert_eq!(report["code"], "operation_failed", "{report}");
    assert_eq!(report["reason"], reason, "wrong remote reason in {report}");
    assert_eq!(report["completed"], json!(completed), "{report}");
    for stream in [&output.stdout, &output.stderr] {
        let stream = str::from_utf8(stream)?;
        for private in [URI, "token=not_for_scripts", "private-host", "private-file"] {
            assert!(!stream.contains(private), "{stream}");
        }
    }
    assert_eq!(
        str::from_utf8(&output.stderr)?.matches(diagnostic).count(),
        1,
        "the diagnosis must be printed once"
    );
    Ok(())
}

#[test]
fn reports_remote_executable_and_host_validation_failures() -> Result<()> {
    let account = Account::try_new()?;
    let missing = account
        .cli()?
        .env("MOCK_REMOTE_PATH", account.root.path().join("tools"))
        .args(["server", "install", URI, "--yes", "--json"])
        .output()?;
    check_remote_failure(
        &missing,
        "install_startup",
        &[],
        "missing_executable",
        "Kade is missing from the remote PATH",
    )?;

    for (setting, value, reason, diagnostic) in [
        ("MOCK_OS", "Darwin", "unsupported_host", "requires Linux"),
        (
            "MOCK_ARCH",
            "x86_64",
            "wrong_architecture",
            "different CPU architecture",
        ),
        (
            "MOCK_MANAGER",
            "0",
            "user_manager_unavailable",
            "running systemd user manager",
        ),
        (
            "MOCK_TRUNCATE",
            "1",
            "incomplete_upload",
            "Incomplete Kade executable transfer",
        ),
        (
            "MOCK_CORRUPT",
            "1",
            "upload_digest_mismatch",
            "does not match the local file",
        ),
    ] {
        let output = account
            .install()?
            .env(setting, value)
            .args(["--yes", "--json"])
            .output()?;
        check_remote_failure(
            &output,
            "upload_executable",
            &["read_executable"],
            reason,
            diagnostic,
        )?;
        account.assert_clean_upload(&[])?;
    }
    let directory = account.home.join(".kade-ssh");
    fs::create_dir_all(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755))?;
    let output = account.install()?.args(["--yes", "--json"]).output()?;
    check_remote_failure(
        &output,
        "upload_executable",
        &["read_executable"],
        "unsafe_upload_directory",
        "must be owned by the SSH user and have mode 0700",
    )?;
    account.assert_clean_upload(&[])
}

#[test]
fn reports_missing_systemctl_and_full_storage_in_the_shell() -> Result<()> {
    let account = Account::try_new()?;
    let tools = account.root.path().join("tools");
    let remote_path = account.root.path().join("no-systemctl");
    fs::create_dir(&remote_path)?;
    account.tool("kade", "exit 0")?;
    symlink(tools.join("kade"), remote_path.join("kade"))?;
    symlink(tools.join("uname"), remote_path.join("uname"))?;

    for (mut command, stage, completed) in [
        (
            account.install()?,
            "upload_executable",
            ["read_executable"].as_slice(),
        ),
        (
            {
                let mut command = account.cli()?;
                command.args(["server", "install", URI]);
                command
            },
            "install_startup",
            [].as_slice(),
        ),
    ] {
        let output = command
            .env("MOCK_REMOTE_PATH", &remote_path)
            .args(["--yes", "--json"])
            .output()?;
        check_remote_failure(
            &output,
            stage,
            completed,
            "systemctl_missing",
            "The Linux host needs the systemctl command",
        )?;
    }

    account.tool(
        "mkdir",
        "printf \"mkdir: cannot create directory '/private-file': No space left on device\\n\" >&2; exit 1",
    )?;
    let output = account.install()?.args(["--yes", "--json"]).output()?;
    check_remote_failure(
        &output,
        "upload_executable",
        &["read_executable"],
        "remote_storage_full",
        "The Linux host has no free space for the Kade install",
    )?;
    assert!(!account.service_log().exists());
    account.assert_clean_upload(&[])
}

#[test]
fn reports_remote_service_failures_without_private_output() -> Result<()> {
    let account = Account::try_new()?;
    for (message, reason, diagnostic) in [
        (
            "Refusing to change kade-workspace.service from /private-file",
            "service_refused",
            "Refusing to change the remote Kade user service",
        ),
        (
            "The Kade user service did not start",
            "service_start_failed",
            "The Kade user service did not start",
        ),
        (
            "systemctl failed (exit status: 1): Failed to connect to bus: No medium found",
            "user_manager_unavailable",
            "running systemd user manager",
        ),
        (
            "Cannot write /private-file\n\nCaused by:\n    No space left on device (os error 28)",
            "remote_storage_full",
            "The Linux host has no free space for the Kade install",
        ),
    ] {
        let output = account
            .install()?
            .env("MOCK_SERVICE_ERROR", message)
            .args(["--yes", "--json"])
            .output()?;
        check_remote_failure(
            &output,
            "install_startup",
            &["read_executable", "upload_executable"],
            reason,
            diagnostic,
        )?;
    }

    for (message, reason) in [
        (
            "Stop the Kade user service before replacing the executable",
            "service_must_stop",
        ),
        (
            "Stop the Kade workspace before replacing the executable",
            "workspace_must_stop",
        ),
    ] {
        let output = account
            .install()?
            .arg("--replace-binary")
            .arg(&account.artifact)
            .env("MOCK_SERVICE_ERROR", message)
            .args(["--yes", "--json"])
            .output()?;
        check_remote_failure(
            &output,
            "install_startup",
            &["read_executable"],
            reason,
            message,
        )?;
    }
    assert_eq!(
        fs::read(account.binary())?,
        fs::read(&account.artifact)?,
        "a refused replacement must preserve the installed executable"
    );
    account.assert_clean_upload(&["kade"])
}

#[test]
fn reports_ssh_transport_causes_without_forwarding_openssh_output() -> Result<()> {
    let account = Account::try_new()?;
    fs::OpenOptions::new()
        .write(true)
        .open(&account.artifact)?
        .set_len(2 * 1024 * 1024)?;
    account.tool("ssh", "printf '%s\\n' \"$MOCK_SSH_ERROR\" >&2; exit 255")?;
    for (message, reason, diagnostic) in [
        (
            "ssh: connect to host private-host port 2222: Connection refused",
            "ssh_connection_refused",
            "SSH connection refused",
        ),
        (
            "ssh: connect to host private-host port 2222: Operation timed out",
            "ssh_timeout",
            "SSH timed out",
        ),
        (
            "alice@private-host: Permission denied (publickey).",
            "ssh_authentication_failed",
            "SSH authentication failed",
        ),
        (
            "token=not_for_scripts",
            "ssh_transport_failed",
            "SSH connection failed",
        ),
    ] {
        let output = account
            .install()?
            .env("MOCK_SSH_ERROR", message)
            .args(["--yes", "--json"])
            .output()?;
        check_remote_failure(
            &output,
            "upload_executable",
            &["read_executable"],
            reason,
            diagnostic,
        )?;
    }
    let output = account
        .install()?
        .env("PATH", &account.home)
        .args(["--yes", "--json"])
        .output()?;
    check_remote_failure(
        &output,
        "upload_executable",
        &["read_executable"],
        "ssh_unavailable",
        "Cannot run OpenSSH",
    )?;
    assert!(!account.service_log().exists());
    account.assert_clean_upload(&[])
}

#[test]
fn reports_ssh_bootstrap_failure_without_private_output() -> Result<()> {
    let account = Account::try_new()?;
    let output = account
        .install()?
        .args([
            "--label",
            "PrivateHost",
            "--write-dir",
            "/home/alice/private-incoming",
            "--yes",
            "--json",
        ])
        .output()?;
    rejected(&output, "Could not pair with or save the SSH host");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["status"], "failed");
    assert_eq!(report["stage"], "save_host");
    assert_eq!(report["code"], "operation_failed");
    assert_eq!(
        report["completed"],
        json!([
            "read_executable",
            "upload_executable",
            "install_startup",
            "enable_publisher"
        ])
    );
    assert!(report.get("saved_label").is_none());
    assert!(fs::read_to_string(account.root.path().join("ssh.log"))?.contains("peer bootstrap"));

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for private in [
        URI,
        "PrivateHost",
        "private-incoming",
        "token=not_for_scripts",
    ] {
        assert!(!stderr.contains(private), "{stderr}");
        assert!(!stdout.contains(private), "{stdout}");
    }
    let output = account
        .install()?
        .env("MOCK_BOOTSTRAP_SSH_FAILURE", "1")
        .args(["--label", "PrivateHost", "--yes", "--json"])
        .output()?;
    check_remote_failure(
        &output,
        "save_host",
        &[
            "read_executable",
            "upload_executable",
            "install_startup",
            "enable_publisher",
        ],
        "ssh_transport_failed",
        "SSH connection failed",
    )?;
    assert!(
        serde_json::from_slice::<Value>(&output.stdout)?
            .get("saved_label")
            .is_none()
    );
    Ok(())
}

#[test]
fn rejects_unconfirmed_or_invalid_local_inputs_before_ssh() -> Result<()> {
    let account = Account::try_new()?;
    rejected(&account.install()?.output()?, "--yes");
    rejected(
        &account
            .cli()?
            .args(["server", "install", URI, "--replace-binary"])
            .arg(&account.artifact)
            .output()?,
        "required",
    );
    rejected(
        &account
            .cli()?
            .args(["server", "install", "--binary"])
            .arg(&account.artifact)
            .output()?,
        "required",
    );
    rejected(
        &account
            .cli()?
            .args(["server", "uninstall", URI, "--binary"])
            .arg(&account.artifact)
            .output()?,
        "unexpected argument",
    );
    rejected(
        &account
            .cli()?
            .args(["server", "install", "--channel", "stable"])
            .output()?,
        "required",
    );
    rejected(
        &account.install()?.args(["--channel", "stable"]).output()?,
        "cannot be used with",
    );
    rejected(
        &account
            .cli()?
            .args(["server", "install", URI, "--channel", "bogus"])
            .output()?,
        "Use stable, preview, or snapshot",
    );
    rejected(
        &account
            .cli()?
            .args(["server", "install", "--label", "Studio"])
            .output()?,
        "required",
    );
    for label in ["local", "account:bob", "unix:///tmp/other", " Studio", ""] {
        rejected(
            &account
                .install()?
                .args(["--label", label, "--yes"])
                .output()?,
            "invalid value",
        );
    }
    fs::write(&account.artifact, b"not a linux elf")?;
    rejected(&account.install()?.arg("--yes").output()?, "ELF");
    assert!(!account.root.path().join("ssh.log").exists());
    Ok(())
}

#[test]
fn rejects_incompatible_hosts_and_rolls_back_an_invalid_upload() -> Result<()> {
    let account = Account::try_new()?;
    for (setting, value, error) in [
        ("MOCK_OS", "Darwin", "requires Linux"),
        ("MOCK_ARCH", "x86_64", "different CPU architecture"),
        ("MOCK_MANAGER", "0", "running systemd user manager"),
        ("MOCK_VERSION", "other", "match the expected version"),
        ("MOCK_PROTOCOL", "0", "different workspace protocol"),
        ("MOCK_TRUNCATE", "1", "Incomplete Kade executable transfer"),
        ("MOCK_CORRUPT", "1", "does not match the local file"),
    ] {
        rejected(
            &account
                .install()?
                .env(setting, value)
                .arg("--yes")
                .output()?,
            error,
        );
        account.assert_clean_upload(&[])?;
        assert!(!account.service_log().exists());
    }
    succeeded(&account.install()?.arg("--yes").output()?);
    account.assert_clean_upload(&["kade"])
}

#[test]
fn sends_an_explicit_upgrade_to_the_verified_executable() -> Result<()> {
    let account = Account::try_new()?;
    let old = account.root.path().join("previous.elf");
    fs::copy(&account.artifact, &old)?;
    succeeded(&account.install()?.arg("--yes").output()?);
    fs::write(
        &account.artifact,
        [elf(183).as_slice(), b"replacement"].concat(),
    )?;

    let output = account
        .install()?
        .arg("--replace-binary")
        .arg(&old)
        .arg("--yes")
        .output()?;
    let stderr = succeeded(&output);
    assert!(
        stderr.contains("only if the workspace is stopped"),
        "{stderr}"
    );
    let log = fs::read_to_string(account.service_log())?;
    let arguments = log.lines().collect::<Vec<_>>();
    assert_eq!(
        &arguments[5..8],
        ["server", "install-stage", "replace"],
        "{log}"
    );
    let mut checksum = Command::new("sha256sum")
        .stdin(fs::File::open(old)?)
        .output()?;
    assert!(checksum.status.success(), "{checksum:?}");
    checksum.stdout.truncate(64);
    assert_eq!(arguments[8], String::from_utf8(checksum.stdout)?, "{log}");
    assert_eq!(arguments[9], "--user", "{log}");
    assert_eq!(arguments.len(), 10, "{log}");

    let ssh = fs::read_to_string(account.root.path().join("ssh.log"))?;
    for option in [
        "ClearAllForwardings=yes",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ControlPath=none",
    ] {
        assert_eq!(
            ssh.lines().filter(|arg| *arg == option).count(),
            3,
            "{option}"
        );
    }
    let legacy = account
        .install()?
        .env("MOCK_STAGES", "0")
        .arg("--replace-binary")
        .arg(account.root.path().join("previous.elf"))
        .arg("--yes")
        .output()?;
    succeeded(&legacy);
    let latest = fs::read_to_string(account.service_log())?;
    assert!(latest.ends_with(&format!(
        "server\ninstall\n--user\n--replace-upload\n{}\n",
        arguments[8]
    )));
    account.assert_clean_upload(&["kade"])
}

#[test]
fn preserves_installed_and_unmanaged_files_and_recovers_after_service_failure() -> Result<()> {
    let account = Account::try_new()?;
    let directory = account
        .binary()
        .parent()
        .context("upload directory")?
        .to_path_buf();
    fs::create_dir(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755))?;
    let other = account.root.path().join("other");
    fs::write(&other, b"other program")?;
    symlink(&other, account.binary())?;
    rejected(&account.install()?.arg("--yes").output()?, "mode 0700");

    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    rejected(
        &account.install()?.arg("--yes").output()?,
        "regular executable",
    );
    assert_eq!(fs::read(&other)?, b"other program");
    fs::remove_file(account.binary())?;
    rejected(
        &account
            .install()?
            .env("MOCK_SERVICE", "0")
            .arg("--yes")
            .output()?,
        "SSH service setup failed",
    );
    let before = fs::read(account.binary())?;
    assert_eq!(before, fs::read(&account.artifact)?);

    fs::write(&account.artifact, [before.as_slice(), b"changed"].concat())?;
    rejected(
        &account.install()?.arg("--yes").output()?,
        "different Kade executable",
    );
    assert_eq!(fs::read(account.binary())?, before);
    succeeded(
        &account
            .cli()?
            .args(["server", "install", URI, "--yes"])
            .output()?,
    );
    account.assert_clean_upload(&["kade"])
}

#[test]
fn a_publisher_service_failure_stops_before_pairing_or_saving() -> Result<()> {
    let account = Account::try_new()?;
    rejected(
        &account
            .install()?
            .env("MOCK_PUBLISHER", "0")
            .args(["--label", "Studio", "--yes"])
            .output()?,
        "Could not enable the workspace publisher",
    );
    assert!(!account.root.path().join("bootstrap.log").exists());
    let saved = account.cli()?.args(["hosts", "--json"]).output()?;
    succeeded(&saved);
    assert_eq!(serde_json::from_slice::<Value>(&saved.stdout)?, json!([]));
    Ok(())
}

#[test]
fn named_upload_grants_require_labeled_ssh_setup() -> Result<()> {
    let account = Account::try_new()?;
    for args in [
        vec!["--write-dir", "/home/alice/incoming"],
        vec![URI, "--write-dir", "/home/alice/incoming", "--yes"],
        vec![URI, "--write-tree", "/home/alice/tree", "--yes"],
        vec![URI, "--write-group-tree", "/home/alice/team", "--yes"],
        vec![URI, "--clear-write-dirs", "--yes"],
    ] {
        rejected(
            &account
                .cli()?
                .args(["server", "install"])
                .args(args)
                .output()?,
            "Use --label",
        );
    }
    for path in ["incoming", "/home/alice/new\nline"] {
        rejected(
            &account
                .install()?
                .args(["--label", "Studio", "--write-dir", path, "--yes"])
                .output()?,
            "Use an absolute Linux directory path",
        );
    }
    rejected(
        &account
            .install()?
            .args([
                "--label",
                "Studio",
                "--write-dir",
                "/home/alice/incoming",
                "--clear-write-dirs",
                "--yes",
            ])
            .output()?,
        "cannot be used with",
    );
    assert!(!account.root.path().join("ssh.log").exists());
    Ok(())
}

#[test]
fn tree_grant_approval_identifies_the_scope_and_group() -> Result<()> {
    let account = Account::try_new()?;
    let output = account
        .install()?
        .env("MOCK_PUBLISHER", "0")
        .args([
            "--label",
            "Studio",
            "--write-tree",
            "/home/alice/project",
            "--write-group-tree",
            "/home/alice/our work",
            "--yes",
        ])
        .output()?;
    rejected(&output, "Could not enable the workspace publisher");
    let notice = String::from_utf8(output.stderr)?;
    assert!(notice.contains("/home/alice/project and its owned subdirectories"));
    assert!(notice.contains("/home/alice/our work and its owned subdirectories, including paths writable by a group that the account belongs to"));
    assert!(fs::read_to_string(account.service_log())?.ends_with(
        "install-stage\npublisher\n--write-tree\n/home/alice/project\n--write-group-tree\n/home/alice/our work\n"
    ));
    Ok(())
}

#[test]
fn named_upload_grants_arrive_as_separate_arguments() -> Result<()> {
    let account = Account::try_new()?;
    let paths = [
        "/home/alice/incoming ' ;$() %h \"quotes\"",
        "/home/alice/other directory",
    ];
    let output = account
        .install()?
        .env("MOCK_PUBLISHER", "0")
        .args([
            "--label",
            "Studio",
            "--write-dir",
            paths[0],
            "--write-dir",
            paths[1],
            "--yes",
        ])
        .output()?;
    rejected(&output, "Could not enable the workspace publisher");
    let notice = String::from_utf8(output.stderr)?;
    assert!(notice.contains(&format!("{paths:?}")));
    assert!(notice.contains("Every device that the publisher authorizes"));
    assert!(
        fs::read_to_string(account.service_log())?.ends_with(&format!(
            "install-stage\npublisher\n--write-dir\n{}\n--write-dir\n{}\n",
            paths[0], paths[1]
        ))
    );

    let output = account
        .cli()?
        .env("MOCK_PUBLISHER", "0")
        .env("MOCK_STAGES", "0")
        .args([
            "server",
            "install",
            URI,
            "--label",
            "Studio",
            "--clear-write-dirs",
            "--yes",
        ])
        .output()?;
    rejected(&output, "Could not enable the workspace publisher");
    assert!(String::from_utf8(output.stderr)?.contains("Remove all named upload grants"));
    assert!(
        fs::read_to_string(account.service_log())?
            .ends_with("--enable-workspace-publisher\n--clear-write-dirs\n")
    );
    assert!(!account.root.path().join("bootstrap.log").exists());
    Ok(())
}

fn remote_command(workspace: &Path) -> process::Command {
    let mut command = process::Command::new(env!("CARGO_BIN_EXE_kade"));
    command
        .current_dir(workspace)
        .env("HOME", workspace)
        .env("XDG_RUNTIME_DIR", workspace)
        .env("XDG_CONFIG_HOME", workspace)
        .env("XDG_DATA_HOME", workspace)
        .env("XDG_STATE_HOME", workspace)
        .env("KADE_IDENTITY_FILE", workspace.join("remote.key"))
        .env("KADE_SOCKET", workspace.join("tty.sock"))
        .env_remove("KADE_SERVER")
        .kill_on_drop(true);
    command
}

#[tokio::test]
async fn installs_and_saves_a_usable_label_without_changing_the_remote_path() -> Result<()> {
    let account = Account::try_new()?;
    let root = account.root.path();
    let workspace = kade_paths::private_tempdir_in(Path::new("/tmp"), "kade-")?;
    let workspace = workspace.path();

    time::timeout(Duration::from_secs(35), async {
        let device = account.cli()?.args(["peer", "id"]).output()?;
        succeeded(&device);
        fs::write(root.join("device"), &device.stdout)?;
        let mut host = remote_command(workspace).args(["host", "--bare"]).spawn()?;
        while !workspace.join("tty.sock").exists() {
            assert!(host.try_wait()?.is_none(), "Workspace exited");
            time::sleep(Duration::from_millis(20)).await;
        }

        let mut publisher = remote_command(workspace)
            .args([
                "peer",
                "serve",
                "--direct-only",
                "--session-dir",
                ".",
                "--allow",
            ])
            .arg(str::from_utf8(&device.stdout)?.trim())
            .stdout(Stdio::piped())
            .spawn()?;
        let ticket = BufReader::new(publisher.stdout.take().context("publisher stdout")?)
            .lines()
            .next_line()
            .await?
            .context("host address")?;
        let bootstrap = address::bootstrap(&address::connection(&ticket)?.addr, None)?;
        assert_ne!(
            address::connection(&bootstrap)?.hints,
            [],
            "direct address for initial connection"
        );
        fs::write(root.join("ticket"), bootstrap)?;

        let label = "Studio's build box";
        for _ in 0..2 {
            let result = process::Command::from(account.install()?)
                .args(["--label", label, "--yes", "--json"])
                .output()
                .await?;
            let stderr = succeeded(&result);
            assert!(stderr.contains("persistent access to the workspace and its shells"));
            assert!(stderr.contains("Start the workspace publisher whenever the workspace starts"));
            let report = serde_json::from_slice::<Value>(&result.stdout)?;
            assert_eq!(report["status"], "installed");
            assert_eq!(report["saved_label"], label);
            assert_eq!(
                report["completed"],
                json!([
                    "read_executable",
                    "upload_executable",
                    "install_startup",
                    "enable_publisher",
                    "save_host"
                ])
            );
        }
        assert_eq!(
            fs::read_to_string(account.service_log())?
                .matches("\ninstall-stage\npublisher\n")
                .count(),
            2
        );
        assert_eq!(
            fs::read_to_string(root.join("bootstrap.log"))?,
            format!("{}\n", account.binary().display()).repeat(2)
        );

        check_saved_host(&account, &ticket, label)?;

        fs::write(root.join("ticket"), &ticket)?;
        let path_binary = root.join("tools/kade");
        account.tool("kade", "exit 97")?;
        fs::remove_file(account.binary())?;
        succeeded(
            &process::Command::from(account.cli()?)
                .args(["server", "install", URI, "--label", "Existing", "--yes"])
                .output()
                .await?,
        );
        assert!(
            fs::read_to_string(root.join("bootstrap.log"))?
                .ends_with(&format!("{}\n", path_binary.display()))
        );
        check_saved_host(&account, &ticket, "Existing")?;
        symlink(path_binary, account.binary())?;
        rejected(
            &account
                .cli()?
                .args(["server", "install", URI, "--label", "Unsafe", "--yes"])
                .output()?,
            "regular executable",
        );
        check_saved_host(&account, &ticket, "Existing")?;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

fn check_saved_host(account: &Account, ticket: &str, label: &str) -> Result<()> {
    let result = account.cli()?.args(["hosts", "--json"]).output()?;
    succeeded(&result);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout)?,
        json!([{"label": label, "key": address::public_id(ticket)?, "source": "local"}]),
        "the saved label must resolve to the verified publisher"
    );
    succeeded(
        &account
            .cli()?
            .args(["--server", label, "session", "list"])
            .output()?,
    );
    Ok(())
}

#[tokio::test]
async fn named_upload_grants_require_publisher_consent() -> Result<()> {
    for write_dir in [None, Some("/home/alice/incoming")] {
        let account = Account::try_new()?;
        let mut command = account.install()?;
        command.args(["--label", "Studio", "--json"]);
        if let Some(path) = write_dir {
            command.args(["--write-dir", path]);
        }
        decline_pairing(&account, command, write_dir).await?;
    }
    Ok(())
}

async fn decline_pairing(
    account: &Account,
    command: Command,
    write_dir: Option<&str>,
) -> Result<()> {
    let pty = native_pty_system().openpty(PtySize::default())?;
    let tty = fs::File::options()
        .read(true)
        .write(true)
        .open(pty.master.tty_name().context("PTY name")?)?;
    let mut writer = pty.master.take_writer()?;
    let mut child = process::Command::from(command)
        .stdin(tty)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut output = child.stderr.take().context("Kade stderr")?;

    let prompt = read_prompt(&mut output).await?;
    assert!(prompt.contains("Upload and verify"), "{prompt}");
    writer.write_all(b"yes\n")?;
    let prompt = read_prompt(&mut output).await?;
    assert!(prompt.contains("Install and start"), "{prompt}");
    writer.write_all(b"yes\n")?;
    let scope = read_prompt(&mut output).await?;
    assert!(
        scope.contains("persistent access")
            && scope.contains("current account")
            && scope.contains("network addresses"),
        "{scope}"
    );
    if let Some(path) = write_dir {
        assert!(scope.contains(path), "{scope}");
    }
    assert!(
        account.service_log().exists(),
        "service setup precedes pairing"
    );
    writer.write_all(b"no\n")?;
    child.stderr = Some(output);
    let refused = child.wait_with_output().await?;
    rejected(&refused, "Canceled");
    let report = serde_json::from_slice::<Value>(&refused.stdout)?;
    assert_eq!(report["status"], "refused", "the operator refused approval");
    assert_eq!(
        report["stage"], "enable_publisher",
        "the approval applies to publisher setup"
    );
    assert_eq!(
        report["code"], "canceled",
        "the operator declined the prompt"
    );
    assert_eq!(
        report["completed"],
        json!(["read_executable", "upload_executable", "install_startup"]),
        "startup remains installed after publisher approval is refused"
    );
    assert!(
        report.get("saved_label").is_none(),
        "no label after refusal"
    );
    assert!(
        !fs::read_to_string(account.service_log())?.contains("\ninstall-stage\npublisher\n"),
        "declining access must leave the publisher disabled"
    );
    assert!(
        !account.root.path().join("bootstrap.log").exists(),
        "no device grant after refusal"
    );
    let result = account.cli()?.args(["hosts", "--json"]).output()?;
    succeeded(&result);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout)?,
        json!([]),
        "no label after refusal"
    );
    Ok(())
}

#[tokio::test]
async fn asks_for_each_remote_step() -> Result<()> {
    let account = Account::try_new()?;
    decline_service_change(&account, account.install()?, false).await
}

#[tokio::test]
async fn declining_the_replacement_leaves_ssh_unused() -> Result<()> {
    let account = Account::try_new()?;
    let mut command = account.install()?;
    command.arg("--replace-binary").arg(&account.artifact);
    decline_service_change(&account, command, true).await
}

async fn decline_service_change(account: &Account, command: Command, replace: bool) -> Result<()> {
    let pty = native_pty_system().openpty(PtySize::default())?;
    let tty = fs::File::options()
        .read(true)
        .write(true)
        .open(pty.master.tty_name().context("PTY name")?)?;
    let mut writer = pty.master.take_writer()?;
    let mut command = process::Command::from(command);
    let mut child = command
        .stdin(tty)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut output = child.stderr.take().context("Kade stderr")?;

    time::timeout(Duration::from_secs(10), async {
        let first = read_prompt(&mut output).await?;
        assert!(first.contains("Upload and verify"), "{first}");
        assert!(
            !account.root.path().join("ssh.log").exists(),
            "SSH ran before confirmation"
        );
        writer.write_all(b"yes\n")?;

        let second = read_prompt(&mut output).await?;
        if replace {
            assert!(
                second.contains("Replace the matching installed executable"),
                "{second}"
            );
            assert!(
                !account.root.path().join("ssh.log").exists(),
                "SSH ran before replacement confirmation"
            );
        } else {
            assert!(second.contains("Install and start"), "{second}");
            assert_eq!(
                fs::read(account.binary())?,
                fs::read(&account.artifact)?,
                "upload did not complete before the second prompt"
            );
        }
        writer.write_all(b"no\n")?;
        assert!(
            !child.wait().await?.success(),
            "declined install reported success"
        );
        assert!(
            !account.service_log().exists(),
            "service setup ran after the operator declined"
        );
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

async fn read_prompt(output: &mut ChildStderr) -> Result<String> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"Continue? [y/N] ") {
        bytes.push(output.read_u8().await?);
    }
    Ok(String::from_utf8(bytes)?)
}
