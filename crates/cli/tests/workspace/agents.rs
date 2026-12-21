//! Exercise the installed hook protocol and observe what the restarted process receives.

mod real;

use crate::fixture::{self, HOST};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rusqlite::Connection;
use serde_json::json;
use std::os::unix::fs as unix;
use std::path::{Path, PathBuf};
use std::{env, fs};

const SESSION: &str = "b36ef561-ac47-4be2-867a-c7086df02dcb";

fn write_event(root: &Path, event: &str, transcript: &Path, project: &Path) {
    fs::write(transcript, "conversation\n").unwrap();
    let event = json!({
        "hook_event_name": event,
        "session_id": SESSION,
        "transcript_path": transcript,
        "cwd": project,
    });
    fs::write(root.join("hook.json"), event.to_string()).unwrap();
}

// macOS has no setsid command.
const DETACH: &str = "perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV or die' --";

fn executable(name: &str) -> PathBuf {
    let path = env::var_os("PATH").unwrap();
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("Missing {name}"))
}

fn wait_for_hint(root: &Path) -> String {
    let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    fixture::wait_for("a signed program restart hint", || {
        db.query_row("SELECT command FROM workspace_hints", [], |row| row.get(0))
            .ok()
    })
}

fn expect_project(root: &Path, socket: &Path, project: &Path) {
    fixture::run(
        socket,
        &["send", "--submit", "main", r#"pwd > "$HOME/after""#],
    );

    let cwd = fixture::wait_for("shell input after agent exit", || {
        fs::read_to_string(root.join("after"))
            .ok()
            .filter(|text| text.ends_with('\n'))
    });
    assert_eq!(Path::new(cwd.trim_end_matches('\n')), project);
}

fn install_agent<'a>(
    root: &Path,
    project: &Path,
    agent: &str,
    transcript: &'a Path,
) -> (&'static str, Vec<&'a str>) {
    let event = if agent == "codex" {
        "Stop"
    } else {
        "SessionStart"
    };
    write_event(root, event, transcript, project);

    let (invocation, report, expected) = if agent == "claude" {
        (
            "claude --model=sonnet --continue --permission-mode plan --verbose 'fix the bug' --add-dir ../api ../web",
            format!(r#"{DETACH} "$HOME/bin/kade" skill hook claude < "$HOME/hook.json""#),
            vec![
                "--resume",
                SESSION,
                "--model",
                "sonnet",
                "--permission-mode",
                "plan",
            ],
        )
    } else if agent == "codex" {
        (
            "codex -a untrusted -s read-only -m gpt-5 'fix the bug'",
            format!(r#"{DETACH} "$HOME/bin/kade" skill hook codex < "$HOME/hook.json""#),
            vec![
                "resume",
                SESSION,
                "--sandbox",
                "read-only",
                "--ask-for-approval",
                "untrusted",
            ],
        )
    } else {
        fs::write(root.join("file"), transcript.as_os_str().as_encoded_bytes()).unwrap();
        (
            "pi",
            r#""$HOME/bin/kade" skill hook pi "$$" "$PWD" "$(cat "$HOME/file")""#.to_owned(),
            vec!["--session", transcript.to_str().unwrap()],
        )
    };

    let program = root.join("bin").join(agent);
    fixture::write_executable(
        &program,
        &format!(
            r#"#!/bin/sh
{report}
touch "$HOME/hook-done"
if [ -f "$HOME/restart" ]; then
    printf '%s\n' "$PWD" "$KADE_INIT" "${{MANUAL-unset}}" "$@" > "$HOME/resumed.part"
    mv "$HOME/resumed.part" "$HOME/resumed"
fi
read -r line
if [ "$line" = restrict ]; then
    exec "$0" --settings '{{"permissions":{{"deny":["Edit"]}}}}'
fi
"#,
        ),
    );

    (invocation, expected)
}

fn restart_shell(root: &Path) -> PathBuf {
    let shell = root.join("bin/bash");
    unix::symlink(executable("bash"), &shell).unwrap();
    fs::write(root.join(".bash_profile"), ". \"$HOME/.bashrc\"\n").unwrap();
    fs::write(
        root.join(".bashrc"),
        r#"export KADE_INIT=ready
printf 1 >> "$HOME/setup-count"
PS1='shell-ready> '
set -- startup arguments
"#,
    )
    .unwrap();
    shell
}

fn wait_for_prompt(socket: &Path) {
    fixture::wait_for("the interactive prompt", || {
        fixture::run(socket, &["capture", "main", "--screen"])
            .contains("shell-ready>")
            .then_some(())
    });
}

#[test]
fn native_codex_returns_to_the_project_without_a_transcript_path() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let bin = root.join("bin");
    let project = root.join("work tree");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&project).unwrap();
    let socket = root.join("tty.sock");
    let search = fixture::search_path(&[&bin]);
    let start =
        |shell: &Path| fixture::spawn_host_with_path(root, &socket, shell, true, Some(&search));
    let encoded = ["codex", "resume", SESSION, "--no-daemon"]
        .map(|arg| STANDARD.encode(arg))
        .join(",");
    let cwd = STANDARD.encode(project.as_os_str().as_encoded_bytes());
    fixture::write_executable(
        &bin.join("codex"),
        &format!(
            r#"#!/bin/sh
if [ "$#" -eq 0 ]; then
    body="pid=$$:time=$(date +%s):argv={encoded}:cwd={cwd}"
    mac=$(printf '%s:%s' "$body" "$OSC7577_TOKEN" | sha256sum)
    printf '\033]7577;%s:mac=%s\007' "$body" "${{mac%% *}}"
else
    printf '%s\n' "$PWD" "$@" > "$HOME/resumed.part"
    mv "$HOME/resumed.part" "$HOME/resumed"
fi
read -r line
"#,
        ),
    );

    let mut host = start(Path::new("/bin/sh"));
    fixture::run(
        &socket,
        &["send", "--submit", "main", "cd 'work tree' && codex"],
    );
    wait_for_hint(root);
    host.stop();

    let mut host = start(&restart_shell(root));
    let received = fixture::wait_for("native Codex arguments", || {
        fs::read_to_string(root.join("resumed")).ok()
    });
    assert_eq!(
        received.lines().collect::<Vec<_>>(),
        [project.to_str().unwrap(), "resume", SESSION, "--no-daemon"]
    );
    fixture::run(&socket, &["send", "--submit", "main", "/quit"]);
    wait_for_prompt(&socket);
    expect_project(root, &socket, &project);
    host.stop();
}

#[test]
fn agent_restore_runs_startup_files_and_returns_to_the_project() {
    for (agent, replace_file) in [
        ("claude", false),
        ("codex", false),
        ("codex", true),
        ("pi", false),
        ("pi", true),
    ] {
        let runtime = fixture::private_runtime();
        let root = runtime.path();
        let project = root.join("work tree");
        let socket = root.join("tty.sock");
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        fs::create_dir(&project).unwrap();
        unix::symlink(HOST, bin.join("kade")).unwrap();

        let transcript = root.join("conversation '$(touch injected)' $HOME.jsonl");
        let (invocation, expected) = install_agent(root, &project, agent, &transcript);
        let search = fixture::search_path(&[&bin]);
        let start =
            |shell: &Path| fixture::spawn_host_with_path(root, &socket, shell, true, Some(&search));

        let mut host = start(Path::new("/bin/sh"));
        fixture::run(
            &socket,
            &[
                "send",
                "--submit",
                "main",
                &format!(
                    r#"cd 'work tree' && export PATH="$HOME/bin:$PATH" MANUAL=temporary && {invocation}"#
                ),
            ],
        );

        let hint = wait_for_hint(root);
        let saved: serde_json::Value = serde_json::from_str(&hint).unwrap();
        assert_eq!(saved["arguments"], json!(expected), "{agent}");
        if agent != "pi" {
            assert_eq!(saved["agent"], agent);
        }
        assert!(!hint.contains("fix the bug"));
        assert!(!hint.contains("../api"));
        assert!(!hint.contains("temporary"));
        host.stop();

        fs::write(root.join("restart"), []).unwrap();
        let shell = restart_shell(root);
        if replace_file {
            fs::rename(&transcript, root.join("original")).unwrap();
            fs::write(&transcript, "different conversation\n").unwrap();
        }

        let mut host = start(&shell);
        let marker = root.join("resumed");
        let restarts = if !replace_file && agent != "pi" { 2 } else { 1 };
        if !replace_file {
            let mut args = vec![project.to_str().unwrap(), "ready", "unset"];
            args.extend(expected.iter().copied());
            for turn in 1..=restarts {
                let received = fixture::wait_for(&format!("{agent} arguments"), || {
                    fs::read_to_string(&marker).ok()
                });
                assert_eq!(received.lines().collect::<Vec<_>>(), args);
                let hint = wait_for_hint(root);
                let saved: serde_json::Value = serde_json::from_str(&hint).unwrap();
                assert_eq!(saved["arguments"], json!(expected), "{agent}");
                assert_eq!(
                    fs::read_to_string(root.join("setup-count")).unwrap(),
                    "1".repeat(turn)
                );
                if turn < restarts {
                    host.stop();
                    fs::remove_file(&marker).unwrap();
                    host = start(&shell);
                }
            }
            fixture::run(&socket, &["send", "--submit", "main", "/quit"]);
        }

        wait_for_prompt(&socket);
        expect_project(root, &socket, &project);
        assert_eq!(marker.exists(), !replace_file);
        assert_eq!(
            fs::read_to_string(root.join("setup-count")).unwrap(),
            "1".repeat(restarts)
        );
        assert!(!project.join("injected").exists());

        host.stop();
    }
}

#[test]
fn a_refused_launch_clears_the_same_process_and_returns_to_the_project() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let project = root.join("work tree");
    let bin = root.join("bin");
    let socket = root.join("tty.sock");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&project).unwrap();
    unix::symlink(HOST, bin.join("kade")).unwrap();
    let (invocation, _) = install_agent(root, &project, "claude", &root.join("private.jsonl"));
    let search = fixture::search_path(&[&bin]);
    let start =
        || fixture::spawn_host_with_path(root, &socket, Path::new("/bin/sh"), true, Some(&search));

    let mut host = start();
    fixture::run(
        &socket,
        &[
            "send",
            "--submit",
            "main",
            &format!(r#"cd 'work tree' && export PATH="$HOME/bin:$PATH" && {invocation}"#),
        ],
    );
    wait_for_hint(root);
    let done = root.join("hook-done");
    fixture::wait_for("the first hook to finish", || done.exists().then_some(()));
    fs::remove_file(&done).unwrap();
    fixture::run(&socket, &["send", "--submit", "main", "restrict"]);
    fixture::wait_for("the unsupported hook to finish", || {
        done.exists().then_some(())
    });
    let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    fixture::wait_for("the previous hint to be removed", || {
        let count: i64 = db
            .query_row("SELECT count(*) FROM workspace_hints", [], |row| row.get(0))
            .unwrap();
        (count == 0).then_some(())
    });
    host.stop();

    fs::write(root.join("restart"), []).unwrap();
    let _host = start();
    expect_project(root, &socket, &project);
    assert!(!root.join("resumed").exists());
}

#[test]
fn legacy_and_invalid_hook_records_return_to_the_shell() {
    for (agent, edit) in [
        ("claude", "json_remove(command, '$.agent')"),
        ("codex", "json_remove(command, '$.agent')"),
        ("codex", "json_insert(command, '$.arguments[#]', '--yolo')"),
    ] {
        let runtime = fixture::private_runtime();
        let root = runtime.path();
        let project = root.join("work tree");
        let bin = root.join("bin");
        let socket = root.join("tty.sock");
        fs::create_dir(&bin).unwrap();
        fs::create_dir(&project).unwrap();
        unix::symlink(HOST, bin.join("kade")).unwrap();
        let (invocation, _) = install_agent(root, &project, agent, &root.join("private.jsonl"));
        let search = fixture::search_path(&[&bin]);
        let start = || {
            fixture::spawn_host_with_path(root, &socket, Path::new("/bin/sh"), true, Some(&search))
        };

        let mut host = start();
        fixture::run(
            &socket,
            &[
                "send",
                "--submit",
                "main",
                &format!(r#"cd 'work tree' && export PATH="$HOME/bin:$PATH" && {invocation}"#),
            ],
        );
        wait_for_hint(root);
        host.stop();
        let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
        assert_eq!(
            db.execute(&format!("UPDATE workspace_hints SET command = {edit}"), [])
                .unwrap(),
            1,
        );

        fs::write(root.join("restart"), []).unwrap();
        let _host = start();
        expect_project(root, &socket, &project);
        assert!(!root.join("resumed").exists(), "{agent}: {edit}");
    }
}

#[test]
fn an_agent_update_opens_a_shell_and_logs_the_reason_without_the_path() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    unix::symlink(HOST, bin.join("kade")).unwrap();
    let (invocation, _) = install_agent(root, root, "claude", &root.join("private.jsonl"));
    let search = fixture::search_path(&[&bin]);
    let mut first =
        fixture::spawn_host_with_path(root, &socket, Path::new("/bin/sh"), true, Some(&search));
    fixture::run(&socket, &["send", "--submit", "main", invocation]);
    wait_for_hint(root);
    first.stop();

    let program = bin.join("claude");
    fs::rename(&program, bin.join("previous")).unwrap();
    fixture::write_executable(&program, "#!/bin/sh\ntouch \"$HOME/started\"\n");
    let log = root.join("host.log");
    let _host = fixture::ready_host(
        fixture::host_command(root, Path::new("/bin/sh"), true)
            .env("PATH", search)
            .env("RUST_LOG", "warn")
            .stderr(fs::File::create(&log).unwrap()),
        &socket,
    );
    expect_project(root, &socket, root);
    assert!(!root.join("started").exists());
    let output = fs::read_to_string(log).unwrap();
    let warning = output
        .lines()
        .find(|line| line.contains("ExecutableChanged"))
        .expect("the host should explain the skipped restart");
    assert!(!warning.contains(root.to_str().unwrap()));
    assert!(!warning.contains(SESSION));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_login_agents_resume_in_the_project_and_return_to_the_prompt() {
    for program in ["claude", "codex"] {
        for file in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
            mac_agent(
                program,
                "/bin/zsh",
                &[".zshenv", ".zprofile", ".zshrc", ".zlogin"],
                file,
                if file == ".zshrc" {
                    "user_prompt() { echo yes > \"$HOME/prompt\"; }\nprecmd_functions=(user_prompt)\n"
                } else {
                    ""
                },
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_bash_restores_agents_with_the_interpreter_from_the_login_profile() {
    for file in [".bash_profile", ".bash_login", ".profile"] {
        let prompt = if file == ".bash_profile" {
            "PROMPT_COMMAND='echo yes > \"$HOME/prompt\"'\n"
        } else {
            ""
        };
        mac_agent("codex", "/bin/bash", &[file], file, prompt);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_zsh_resumes_with_a_terminal_after_instant_prompt() {
    let prompt = r#"
exec {input}<&0 {output}>&1 {errors}>&2 0</dev/null 1>"$HOME/startup" 2>&1
restore_terminal() {
    exec 0<&$input 1>&$output 2>&$errors
    echo yes > "$HOME/prompt"
}
show_prompt() {
    precmd_functions=()
    zmodload zsh/sched && sched +0 restore_terminal
}
precmd_functions=(show_prompt)
"#;
    mac_agent("codex", "/bin/zsh", &[".zshrc"], ".zshrc", prompt);
}

#[cfg(target_os = "macos")]
#[test]
fn mac_zsh_resumes_when_the_theme_restores_the_terminal_at_prompt_expansion() {
    let prompt = r#"
exec {input}<&0 {output}>&1 {errors}>&2 0</dev/null 1>"$HOME/startup" 2>&1
typeset -g __p9k_instant_prompt_active=1
_p9k_on_expand() {
    if (( $+__p9k_instant_prompt_active )); then
        unset __p9k_instant_prompt_active
        exec 0<&$input 1>&$output 2>&$errors
        echo yes > "$HOME/prompt"
    fi
}
functions -M _p9k_on_expand
setopt promptsubst
PS1='$((_p9k_on_expand())) '
"#;
    mac_agent("claude", "/bin/zsh", &[".zshrc"], ".zshrc", prompt);
}

#[cfg(target_os = "macos")]
fn mac_agent(program: &str, shell: &str, files: &[&str], path_file: &str, prompt: &str) {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let bin = root.join("Agent tools");
    let project = root.join("work tree");
    let transcript = root.join("conversation.jsonl");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&project).unwrap();
    write_event(root, "SessionStart", &transcript, &project);
    unix::symlink(HOST, bin.join("kade")).unwrap();
    unix::symlink("/bin/sh", bin.join("node")).unwrap();
    for &file in files {
        let path = if file == path_file {
            "export PATH=\"$HOME/Agent tools:$PATH\"\n"
        } else {
            ""
        };
        let prompt = if file == path_file { prompt } else { "" };
        fs::write(
            root.join(file),
            format!("{path}{prompt}export startup_files=\"$startup_files {file}\"\n"),
        )
        .unwrap();
    }

    let flag = if program == "claude" {
        "--resume"
    } else {
        "resume"
    };
    fixture::write_executable(
        &bin.join(program),
        &format!(
            r#"#!/usr/bin/env node
if [ "$#" = 0 ]; then
    {DETACH} kade skill hook {program} < "$HOME/hook.json"
else
    if [ -t 0 ] && [ -t 1 ] && [ -t 2 ]; then
        printf '%s\n' "$PWD" "$startup_files" "$@" > "$HOME/results"
    else
        echo "missing terminal" > "$HOME/results"
    fi
    mv "$HOME/results" "$HOME/resumed"
fi
read -r line
"#
        ),
    );

    let start = || {
        fixture::spawn_host_with_path(
            root,
            &socket,
            Path::new(shell),
            true,
            Some("/usr/bin:/bin:/usr/sbin:/sbin".as_ref()),
        )
    };
    let mut host = start();
    let launch = format!("cd 'work tree' && {program}");
    fixture::run(&socket, &["send", "--submit", "main", &launch]);
    let hint = wait_for_hint(root);
    assert!(
        hint.contains(bin.join(program).to_str().unwrap()),
        "{path_file}"
    );
    host.stop();

    let custom_prompt = !prompt.is_empty();
    let prompt = root.join("prompt");
    if custom_prompt {
        fs::remove_file(&prompt).unwrap();
    }
    let _host = start();
    let results = fixture::wait_for("the restored conversation", || {
        fs::read_to_string(root.join("resumed")).ok()
    });
    let expected = format!(" {}", files.join(" "));
    assert_eq!(
        results.lines().collect::<Vec<_>>(),
        [project.to_str().unwrap(), &expected, flag, SESSION],
        "{program} in {path_file}"
    );
    if shell == "/bin/bash" {
        fixture::run(&socket, &["send", "main", "\x1a"]);
        fixture::wait_for("Bash to suspend the restored agent", || {
            fixture::run(&socket, &["capture", "main", "--screen"])
                .contains("Stopped")
                .then_some(())
        });
        fixture::run(&socket, &["send", "--submit", "main", "fg"]);
    }
    fixture::run(&socket, &["send", "--submit", "main", "/quit"]);
    expect_project(root, &socket, &project);
    if custom_prompt {
        assert!(prompt.exists(), "{path_file}");
    }
}

#[test]
fn codex_clears_the_previous_conversation_when_the_new_one_has_no_file() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let transcript = root.join("transcript");
    write_event(root, "Stop", &transcript, root);
    let next = json!({
        "hook_event_name": "SessionStart",
        "session_id": "6aea8a66-d058-4739-aa41-a70df39a9a75",
        "transcript_path": null,
        "cwd": root
    });
    fs::write(root.join("next.json"), next.to_string()).unwrap();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    fixture::write_executable(
        &bin.join("codex"),
        &format!(
            r#"#!/bin/sh
printf '%s' "$KADE_BLOCK" > block
{DETACH} '{HOST}' skill hook codex < hook.json > stop.out
read -r line
{DETACH} '{HOST}' skill hook codex < next.json > start.out && mv start.out context.json
read -r line
"#
        ),
    );
    let socket = root.join("tty.sock");
    let path = fixture::search_path(&[&bin]);
    let _host =
        fixture::spawn_host_with_path(root, &socket, Path::new("/bin/sh"), true, Some(&path));
    fixture::run(&socket, &["send", "--submit", "main", "codex"]);
    wait_for_hint(root);
    assert_eq!(fs::read(root.join("stop.out")).unwrap(), b"");
    fixture::run(&socket, &["send", "--submit", "main", "next"]);
    let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    fixture::wait_for("the new conversation to clear the previous one", || {
        db.query_row(
            "SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM workspace_hints)",
            [],
            |_| Ok(()),
        )
        .ok()
    });
    let output = fixture::wait_for("the Codex session context", || {
        fs::read(root.join("context.json")).ok()
    });
    let response: serde_json::Value = serde_json::from_slice(&output).unwrap();
    let hook = &response["hookSpecificOutput"];
    assert_eq!(hook["hookEventName"], "SessionStart");
    let block = fs::read_to_string(root.join("block")).unwrap();
    assert_ne!(block, "");
    assert!(
        hook["additionalContext"]
            .as_str()
            .unwrap()
            .ends_with(&format!("Current block ID: {block}."))
    );
}

#[test]
fn detached_hook_cannot_write_a_report_to_redirected_output() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let program = root.join("claude");
    write_event(root, "SessionStart", &root.join("transcript"), root);
    fixture::write_executable(
        &program,
        &format!(
            "#!/bin/sh\n{DETACH} '{HOST}' skill hook claude < hook.json > context && echo finished > done\nread -r line\n"
        ),
    );

    let (mut host, socket) = fixture::spawn_host(root, true);
    fixture::run(
        &socket,
        &["send", "--submit", "main", "./claude > redirected"],
    );
    fixture::wait_for("the detached hook finished", || {
        root.join("done").exists().then_some(())
    });

    assert!(
        fs::read_to_string(root.join("context"))
            .unwrap()
            .contains("Kade")
    );
    assert_eq!(fs::read(root.join("redirected")).unwrap(), b"");

    host.stop();
}
