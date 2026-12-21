//! Run the installed helper with a private socket, configuration and state directory.

use super::{Snapshot, Window};
use crate::fixture::{Process, private_runtime, wait_for};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};
use tempfile::TempDir;

pub(super) struct Rex {
    process: Process,
    root: TempDir,
    executable: PathBuf,
    socket: PathBuf,
}

fn command(executable: &Path, home: &Path) -> Command {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut sandbox = Command::new("/usr/bin/sandbox-exec");
        sandbox
            .arg("-D")
            .arg(format!("FIXTURE={}", home.display()))
            .args(["-p", include_str!("rex.sb")])
            .arg(executable);
        sandbox
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = Command::new(executable);
    cmd.env_clear()
        .env("HOME", home)
        .env("REX_HOME", home.join("rex"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_RUNTIME_DIR", home)
        .env("TMPDIR", home)
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .env("ZDOTDIR", home)
        .env("HISTFILE", home.join("history"))
        .env("ENV", "/dev/null")
        .current_dir(home)
        .stdin(Stdio::null());
    cmd
}

impl Rex {
    pub(super) fn new() -> Self {
        let path = env::var_os("KADE_REFERENCE_CLI")
            .expect("set KADE_REFERENCE_CLI to the installed Rex executable");
        let binary = fs::canonicalize(path).expect("Rex executable");
        let root = private_runtime();
        fs::write(root.path().join("init.lua"), "").unwrap();
        let reference = Self::start(binary, root);
        assert_eq!(
            reference.run(&["session", "list", "--json"])["sessions"],
            json!([])
        );
        reference.run(&["api", "call", "session.create", r#"{"label":"work"}"#]);
        reference
    }

    fn start(executable: PathBuf, root: TempDir) -> Self {
        let socket = root.path().join("rex.sock");
        let child = command(&executable, root.path())
            .args(["server", "run", "--listen"])
            .arg(&socket)
            .arg("--config")
            .arg(root.path().join("init.lua"))
            .arg("--state-dir")
            .arg(root.path().join("server"))
            .args(["--no-fs", "--log-level", "error"])
            .spawn()
            .expect("run isolated Rex");
        let mut reference = Self {
            process: Process(child),
            root,
            executable,
            socket,
        };
        wait_for("isolated Rex socket", || {
            assert!(
                reference.process.0.try_wait().unwrap().is_none(),
                "Rex exited"
            );
            reference.socket.exists().then_some(())
        });
        let status = reference.run(&["api", "call", "server.status"]);
        assert_eq!(status["pid"], reference.process.0.id());
        reference
    }

    pub(super) fn restart(mut self) -> Self {
        self.process.stop();
        Self::start(self.executable, self.root)
    }

    pub(super) fn stop(mut self) {
        self.process.stop();
    }

    #[track_caller]
    pub(super) fn run(&self, args: &[&str]) -> Value {
        let out = command(&self.executable, self.root.path())
            .args(["--autostart=false", "--timeout", "3s", "--server"])
            .arg(&self.socket)
            .args(args)
            .output()
            .expect("run reference command");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if out.stdout.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&out.stdout).expect("reference command returned JSON")
    }

    pub(super) fn shell(&self, args: &[&str]) -> Value {
        let mut command = args.to_vec();
        command.extend(["-s", "work", "--json", "--shell=none", "--", "/bin/sh"]);
        self.run(&command)
    }

    pub(super) fn call(&self, method: &str, args: &Value) -> Value {
        self.run(&[
            "api",
            "call",
            "--session",
            "work",
            method,
            &args.to_string(),
        ])
    }

    pub(super) fn view(&self) -> Value {
        self.call("session.view", &json!({}))
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let blocks = self.call("session.list_blocks", &json!({}));
        let mut detached = BTreeSet::new();
        for block in blocks["blocks"].as_array().unwrap() {
            if block["placement"] == "detached" {
                detached.insert(id(&block["block_id"]));
            }
        }
        Snapshot {
            windows: windows(&self.view()),
            detached,
        }
    }

    pub(super) fn close_and_undo(&self, window: &str) -> Vec<Window> {
        // Both calls must use the same connection to share Undo history.
        let script = r#"
            local session = rex.args.session
            assert(rex.call("session.attach", {session_id = session}))
            assert(rex.call("session.close_window", {
                session_id = session, window_id = rex.args.window, undoable = true
            }))
            local closed = assert(rex.call("session.view", {session_id = session}))
            local restored = assert(rex.call("client.undo_close", {}))
            assert(restored.window_id == rex.args.window)
            return closed
        "#;
        let args = json!({"session": self.view()["session_id"],"window":window});
        windows(&self.run(&["do", "-e", script, "--json", "--args", &args.to_string()]))
    }
}

pub(super) fn id(value: &Value) -> String {
    value.as_str().expect("reference resource ID").to_owned()
}

fn windows(view: &Value) -> Vec<Window> {
    view["windows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let mut blocks = Vec::new();
            visit(&item["layers"][0]["layout"], &mut blocks);
            Window {
                id: id(&item["window_id"]),
                active: item["window_id"] == view["active_window_id"],
                focused: id(&item["focused_block_id"]),
                blocks,
            }
        })
        .collect()
}

fn visit(node: &Value, blocks: &mut Vec<String>) {
    if let Some(split) = node.get("split") {
        visit(&split["before"], blocks);
        visit(&split["after"], blocks);
    } else {
        blocks.push(id(&node["block_id"]));
    }
}
