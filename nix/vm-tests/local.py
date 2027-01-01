"""Exercise the packaged workspace and SSH pairing."""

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


timeout = timedelta(seconds=60)

with subtest("restore the workspace after the packaged service restarts"):
    before = json.loads(workspace("server", "check"))
    saved = sessions()
    host.succeed("systemctl restart kade-workspace-dev.service")
    host.wait_until_succeeds(cli + "server check", timeout=timeout)
    checks.assertNotEqual(json.loads(workspace("server", "check"))["epoch"], before["epoch"])
    checks.assertEqual(sessions(), saved)


client = "kade-client"
remote = "kade-ssh"
user_ids = {user: host.succeed(f"id -u {user}").strip() for user in (client, remote)}


def account_command(user: str, *args: str) -> str:
    return shlex.join([
        "timeout", "60", "runuser", "-u", user, "--", "env",
        f"XDG_RUNTIME_DIR=/run/user/{user_ids[user]}", *args,
    ])


with subtest("pair over SSH with the packaged executable"):
    for user in (client, remote):
        host.succeed(f"loginctl enable-linger {user}")
        host.wait_for_unit(f"user@{user_ids[user]}.service", timeout=timeout)
    host.wait_for_unit("sshd.service")
    source_ssh = f"/home/{client}/.ssh"
    target_ssh = f"/home/{remote}/.ssh"
    host.succeed(
        f"install -d -m700 -o {client} {source_ssh}",
        f"install -d -m700 -o {remote} {target_ssh}",
        account_command(
            client, "ssh-keygen", "-q", "-t", "ed25519", "-N", "",
            "-f", f"{source_ssh}/id_ed25519",
        ),
        f"install -m600 -o {remote} {source_ssh}/id_ed25519.pub {target_ssh}/authorized_keys",
    )
    host_key = host.succeed("cat /etc/ssh/ssh_host_ed25519_key.pub").strip()
    ssh_config = shlex.quote(
        "Host 127.0.0.1\n    BatchMode yes\n    StrictHostKeyChecking yes\n"
    )
    known_host = shlex.quote(f"127.0.0.1 {host_key}")
    host.succeed(account_command(
        client, "sh", "-c",
        f"umask 077 && printf %s {ssh_config} > {source_ssh}/config "
        f"&& echo {known_host} > {source_ssh}/known_hosts",
    ))

    device = host.succeed(account_command(client, "kade", "peer", "id")).strip()
    pair = account_command(client, "ssh", f"{remote}@127.0.0.1", "kade", "peer", "bootstrap", device)
    for _ in range(2):
        checks.assertTrue(host.succeed(pair).strip())
    devices = account_command(remote, "kade", "peer", "devices")
    checks.assertEqual(host.succeed(devices).splitlines(), [device])
    host.succeed(account_command(remote, "kade", "peer", "revoke", device))
    checks.assertNotIn(device, host.succeed(devices).splitlines())
