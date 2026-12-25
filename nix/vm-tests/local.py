"""Exercise the packaged workspace and its Linux user service."""

from datetime import timedelta
import json
import shlex
from unittest import TestCase

checks = TestCase()

start_all()
host.wait_for_console_text(r"Started backdoor\.service", timeout=timedelta(minutes=15))
host.wait_for_unit("kade-workspace-dev.service")
host.wait_until_succeeds("test -S /run/kade-workspace-dev/tty.sock")

with subtest("the Linux installation supplies a single headless CLI"):
    host.succeed("! command -v kade-desktop")
    host.succeed("! command -v kade-host && ! command -v kade-peer")
    checks.assertTrue(host.succeed("kade --version").startswith("kade "))
    checks.assertIn("kade peer serve", host.succeed("kade peer --help"))

with subtest("clients reattach and recover control of the same shell"):
    host.succeed(
        "runuser -u dev -- env KADE_SOCKET=/run/kade-workspace-dev/tty.sock "
        "timeout 45 kade-workspace-test --ignored --nocapture"
    )


cli = "runuser -u dev -- env KADE_SOCKET=/run/kade-workspace-dev/tty.sock kade "


def workspace(*args, expect_failure=False):
    run = host.fail if expect_failure else host.succeed
    return run("timeout 20 " + cli + shlex.join(args) + " 2>&1").strip()


def created_session(receipt):
    checks.assertEqual(receipt["initial_windows"], [])
    return {"id": receipt["id"], "name": receipt["name"]}


def sessions():
    return [json.loads(line) for line in workspace("session", "list").splitlines()]


with subtest("manage a session and preview files as the workspace owner"):
    (initial,) = sessions()
    session = created_session(json.loads(workspace("session", "new", "Release")))
    checks.assertEqual(session["name"], "Release")
    checks.assertEqual(sessions(), [initial, session])

    created = json.loads(workspace("window", "new", "--session", "Release", "--cwd", "/tmp"))
    tab_id = created["id"]
    pane = created["layout"]["blocks"][0]
    split = json.loads(
        workspace("window", "split", tab_id, pane, "left", "--percent", "30", "--label", "Logs")
    )
    checks.assertEqual(split["layout"]["tree"]["r"], 0.3)
    checks.assertEqual(len(split["layout"]["blocks"]), 2)
    checks.assertEqual(json.loads(workspace("window", "list", "--session", "Release")), split)
    other = next(block for block in split["layout"]["blocks"] if block != pane)
    workspace("send", "--submit", other, 'echo "$PWD $$" > /tmp/identity')
    host.wait_until_succeeds("grep -E '^/tmp [0-9]+$' /tmp/identity", timeout=timedelta(seconds=10))

    host.succeed("printf 'API preview' > '/tmp/remote file.txt'")
    catalog = json.loads(workspace("api", "catalog"))
    terminal = next(t for t in catalog["terminals"] if t["block_id"] == other)
    process = {"boot": catalog["epoch"], "block": other, "process": terminal["process_id"]}
    lookup = {"op": "filesystem.resolve", "terminal": process, "paths": ["missing.txt", "remote file.txt"]}
    files = json.loads(workspace("api", "request", json.dumps(lookup)))
    checks.assertEqual(files["records"], [[1, "/tmp/remote file.txt"]])
    read = {"op": "filesystem.preview", "path": files["records"][0][1]}
    preview = json.loads(workspace("api", "request", json.dumps(read)))
    checks.assertEqual(preview["records"], [11])
    checks.assertEqual(bytes(preview["output"]), b"API preview")

    host.succeed("install -d -m700 /tmp/restricted", "touch /tmp/restricted/report.pdf")
    lookup["paths"][0] = "restricted/report.pdf"
    checks.assertEqual(json.loads(workspace("api", "request", json.dumps(lookup))), files)
    lookup["pointed"] = 0
    denied = workspace("api", "request", json.dumps(lookup), expect_failure=True)
    checks.assertIn("Permission denied", denied)

    workspace("session", "close", "Release")
    checks.assertEqual(sessions(), [initial])
    restored = json.loads(workspace("session", "undo", "Release"))
    checks.assertEqual(restored["windows"], [split])
    checks.assertEqual(sessions(), [initial, session])
    workspace("send", "--submit", other, 'echo "$PWD $$" > /tmp/after')
    host.wait_until_succeeds("cmp /tmp/identity /tmp/after", timeout=timedelta(seconds=10))


installer = "kade-install"
remote = "kade-ssh"
channel_user = "kade-channel"
unit = "kade-workspace.service"
timeout = timedelta(seconds=60)
user_ids = {user: host.succeed(f"id -u {user}").strip() for user in (installer, remote, channel_user)}
manager = f"user@{user_ids[installer]}.service"
packaged_workspace = json.loads(workspace("server", "check"))["epoch"]


def account_command(user: str, *args: str, deadline: timedelta = timeout) -> str:
    run_as_user = ["timeout", str(int(deadline.total_seconds())), "runuser", "-u", user, "--"]
    environment = ["env", f"XDG_RUNTIME_DIR=/run/user/{user_ids[user]}"]
    return shlex.join([*run_as_user, *environment, *args])


def workspace_ready(user: str) -> dict:
    host.wait_for_unit(unit, user=user, timeout=timeout)
    return json.loads(
        host.wait_until_succeeds(account_command(user, "kade", "server", "check"), timeout=timeout)
    )


local_unit = f"/home/{installer}/.config/systemd/user/{unit}"
local_cli = account_command(installer, "kade")
local_systemctl = account_command(installer, "systemctl", "--user")
managed_install = account_command(
    installer,
    "systemd-run", "--user", "--wait", "--pipe", "--collect",
    "--setenv=PATH=/run/current-system/sw/bin",
    "/run/current-system/sw/bin/kade", "server", "install",
)

with subtest("refuse to replace another workspace registration"):
    host.succeed(f"systemctl start {manager}")
    host.succeed(account_command(
        installer, "systemd-run", "--user", "--collect", f"--unit={unit}",
        "/run/current-system/sw/bin/sleep", "infinity",
    ))
    denied = host.fail(f"{local_cli} server install --user 2>&1")
    checks.assertIn(f"Refusing to change {unit}", denied)
    host.succeed(f"{local_systemctl} is-active {unit}")
    host.fail(f"test -e {local_unit}")
    host.succeed(f"{local_systemctl} stop {unit}")
    host.wait_until_succeeds(
        f"{local_systemctl} show -p LoadState {unit} | grep -Fx LoadState=not-found",
        timeout=timeout,
    )

with subtest("install startup and keep the live workspace on repeat install"):
    config_dir = f"/home/{installer}/.config/kade"
    config = "return { workspace = { restore_scrollback = true } }"
    host.succeed(account_command(installer, "mkdir", "-p", config_dir))
    host.succeed(account_command(
        installer, "sh", "-c", f"echo {shlex.quote(config)} > {config_dir}/config.lua"
    ))
    host.fail(f"test -e /var/lib/systemd/linger/{installer}")
    host.succeed(managed_install)
    before = workspace_ready(installer)
    host.succeed(f"{local_systemctl} is-enabled {unit} | grep -Fx enabled")
    host.succeed(f"loginctl show-user -p Linger {installer} | grep -Fx Linger=yes")
    host.succeed(managed_install)
    checks.assertEqual(workspace_ready(installer)["epoch"], before["epoch"])

with subtest("save terminal output and restore the session when systemd restarts Kade"):
    session_list = f"{local_cli} session list"
    saved_session = created_session(json.loads(host.succeed(f"{local_cli} session new Recovery")))
    saved_sessions = host.succeed(session_list)
    checks.assertIn(saved_session, [json.loads(line) for line in saved_sessions.splitlines()])
    saved_window = json.loads(host.succeed(f"{local_cli} window new --session Recovery --cwd /tmp"))
    saved_pane = saved_window["layout"]["blocks"][0]
    emit = shlex.quote("printf 'kade-saved-%s\\n' history")
    capture = f"{local_cli} capture {saved_pane} --scrollback | grep -F kade-saved-history"
    host.succeed(f"{local_cli} send --submit {saved_pane} {emit}")
    host.wait_until_succeeds(capture, timeout=timeout)

    host.succeed(f"{local_systemctl} restart {unit}")
    restarted = workspace_ready(installer)
    checks.assertNotEqual(restarted["epoch"], before["epoch"])
    checks.assertEqual(host.succeed(session_list), saved_sessions)
    restored_window = json.loads(host.succeed(f"{local_cli} window list --session Recovery"))
    checks.assertEqual(restored_window, saved_window)
    host.wait_until_succeeds(capture, timeout=timeout)

with subtest("start the saved session when the user manager starts"):
    host.succeed(f"systemctl restart {manager}")
    after = workspace_ready(installer)
    checks.assertNotEqual(after["epoch"], restarted["epoch"])
    checks.assertEqual(host.succeed(session_list), saved_sessions)
    restored_window = json.loads(host.succeed(f"{local_cli} window list --session Recovery"))
    checks.assertEqual(restored_window, saved_window)

with subtest("uninstall startup and leave the workspace offline after a manager restart"):
    host.succeed(f"{local_cli} server uninstall", f"{local_cli} server uninstall")
    host.fail(f"{local_systemctl} is-active {unit}", f"{local_systemctl} is-enabled {unit}")
    host.succeed(f"test ! -e {local_unit} && test ! -L {local_unit}")
    host.succeed(f"loginctl show-user -p Linger {installer} | grep -Fx Linger=yes")
    host.succeed(f"systemctl restart {manager}")
    checks.assertEqual(json.loads(host.succeed(f"{local_cli} server status"))["state"], "offline")
