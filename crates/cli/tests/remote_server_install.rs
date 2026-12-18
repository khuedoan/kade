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
