//! Exercise the public CLI.

use anyhow::{Result, ensure};
use std::fs;
use std::process::Command;

const CLI: &str = env!("CARGO_BIN_EXE_kade");

#[test]
fn cli_help_and_version_do_not_require_a_workspace() -> Result<()> {
    let version = Command::new(CLI).arg("--version").output()?;
    ensure!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout)?,
        format!("kade {}\n", env!("CARGO_PKG_VERSION"))
    );

    let help = Command::new(CLI).arg("--help").output()?;
    ensure!(help.status.success());
    let text = String::from_utf8(help.stdout)?;
    assert!(text.contains("kade peer"));
    assert!(text.contains("kade host"));
    Ok(())
}

#[test]
fn device_policy_uses_machine_sources_without_starting_a_server() -> Result<()> {
    use serde_json::Value;
    let root = tempfile::tempdir()?;
    let socket = root.path().join("no-server");
    let report = Command::new(CLI)
        .env("KADE_SOCKET", &socket)
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path())
        .args(["server", "device-policy", "--json"])
        .output()?;
    ensure!(report.status.success(), "{report:?}");
    let policy: Value = serde_json::from_slice(&report.stdout)?;
    for field in [
        "allow_remote_access",
        "allow_pairing",
        "allow_public_discovery",
    ] {
        assert!(policy[field].is_boolean());
    }
    assert!(!socket.exists());
    Ok(())
}

#[test]
fn completions_include_public_commands_only() -> Result<()> {
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let output = Command::new(CLI).args(["completions", shell]).output()?;
        ensure!(output.status.success(), "{shell}: {output:?}");
        let script = String::from_utf8(output.stdout)?;
        assert!(script.contains("peer"), "{shell}");
        assert!(script.contains("version"), "{shell}");
        assert!(script.contains("resize-divider"), "{shell}");
        assert!(!script.contains("--desktop"), "{shell}");
    }
    Ok(())
}

#[test]
fn peer_commands_use_the_main_executable() -> Result<()> {
    let help = Command::new(CLI).args(["peer", "--help"]).output()?;
    ensure!(help.status.success());
    let help = String::from_utf8(help.stdout)?;
    assert!(help.contains("kade peer"));
    assert!(help.contains("kade peer serve"));
    for command in [
        "invite",
        "bootstrap",
        "serve",
        "devices",
        "revoke",
        "uploads",
    ] {
        assert!(help.contains(command));
    }
    assert!(!help.contains("publisher"));
    let options = Command::new(CLI)
        .args(["peer", "serve", "--help"])
        .output()?;
    ensure!(options.status.success());
    let options = String::from_utf8(options.stdout)?;
    for flag in ["--forward", "--reverse-port", "--pair-confirm", "--pair-qr"] {
        assert!(options.contains(flag));
    }
    for flag in ["--forward-socket", "--reverse-socket", "--ssh-agent"] {
        assert!(options.contains(flag), "{flag}");
    }
    let invalid = Command::new(CLI).args(["peer", "id", "extra"]).output()?;
    assert_eq!(invalid.status.code(), Some(1));
    Ok(())
}

#[test]
fn foreground_forward_help_lists_both_mapping_directions() -> Result<()> {
    let output = Command::new(CLI)
        .args(["forward", "new", "--help"])
        .output()?;
    ensure!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout)?;
    assert!(help.contains("--local"));
    assert!(help.contains("--remote"));
    Ok(())
}

#[test]
fn foreground_forward_rejects_invalid_or_missing_mappings_before_reading_a_key() -> Result<()> {
    for args in [
        &["forward", "new"][..],
        &["forward", "new", "-L", "0:localhost:0"],
        &["forward", "new", "-L", "0:::1:8080"],
        &["forward", "new", "-R", "0:/tmp/../service.sock"],
        &["forward", "new", "-R", "localhost:0:localhost:8080"],
        &["forward", "new", "-R", "/tmp/name:part.sock:localhost:8080"],
    ] {
        let output = Command::new(CLI).args(args).output()?;
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            String::from_utf8(output.stderr)?.starts_with("error:"),
            "{args:?}"
        );
    }
    Ok(())
}

#[test]
fn workspace_help_and_offline_advice_use_the_main_executable() -> Result<()> {
    for command in ["wait", "capture"] {
        let help = Command::new(CLI).args([command, "--help"]).output()?;
        ensure!(help.status.success());
        assert!(String::from_utf8(help.stdout)?.contains(&format!("kade {command} ")));
    }
    let dir = tempfile::tempdir()?;
    let result = Command::new(CLI)
        .args(["server", "check"])
        .env("KADE_SOCKET", dir.path().join("missing.sock"))
        .output()?;
    assert_eq!(result.status.code(), Some(1));
    let advice = "start the host with 'kade host'";
    assert!(String::from_utf8(result.stdout)?.contains(advice));
    assert!(String::from_utf8(result.stderr)?.contains(advice));
    Ok(())
}

#[test]
fn peer_rejects_conflicting_access_and_network_settings_before_connecting() -> Result<()> {
    for flags in [
        &["serve", "--pair-confirm", "--pair-qr"][..],
        &[
            "serve",
            "--relay-url",
            "https://relay.invalid",
            "--direct-only",
        ],
        &["serve", "--forward", "0"],
        &["serve", "--forward-endpoint", "localhost:0"],
        &["serve", "--reverse-listen", "localhost:0"],
        &["reverse", "22", "65536"],
        &["forward", "22", "2022", "--listen-socket", "/tmp/example"],
    ] {
        let result = Command::new(CLI).arg("peer").args(flags).output()?;
        assert_eq!(result.status.code(), Some(1), "{flags:?}");
        assert_eq!(result.stdout, b"");
        assert!(
            String::from_utf8(result.stderr)?.contains("error:"),
            "{flags:?}"
        );
    }
    Ok(())
}

#[test]
fn lua_passes_every_argument_after_the_source_to_the_script() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let script = dir.path().join("args.lua");
    let source = "print(table.concat(kade.args, '|'))";
    fs::write(&script, source)?;
    for args in [&["-e", source][..], &[script.to_str().expect("test path")]] {
        let result = Command::new(CLI)
            .arg("lua")
            .args(args)
            .args(["--help", "-e", "--", "two words"])
            .env("KADE_SOCKET", dir.path().join("absent.sock"))
            .output()?;
        ensure!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"--help|-e|--|two words\n");
    }
    Ok(())
}

#[test]
fn automation_uses_a_separate_lua_state_and_reads_source_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let script = r"
        assert(_VERSION == 'Lua 5.4' and type(kade.request) == 'function')
        assert(type(os.execute) == 'function' and type(io.open) == 'function')
        local out = assert(io.open(kade.args[1], 'wb'))
        out:write(string.dump(function() print('unexpected') end))
        out:close()
    ";
    let chunk = dir.path().join("script.luac");
    let output = Command::new(CLI)
        .args(["lua", "-e", script])
        .arg(&chunk)
        .env("KADE_SOCKET", dir.path().join("absent.sock"))
        .output()?;
    ensure!(output.status.success(), "{output:?}");
    let output = Command::new(CLI)
        .arg("lua")
        .arg(&chunk)
        .env("KADE_SOCKET", dir.path().join("absent.sock"))
        .output()?;
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    Ok(())
}
