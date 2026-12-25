"""Check that Iroh device access follows separate Linux account workspaces."""

from datetime import timedelta
import json
import shlex
from unittest import TestCase

checks = TestCase()

for node in (host, desk, laptop):
    node.start()
    node.wait_for_console_text(r"Started backdoor\.service", timeout=timedelta(minutes=15))
host.wait_for_unit("kade-accounts.target")
devices = {"alice": desk, "bob": laptop}


def save_ticket(name):
    unit = f"kade-peer-{name}.service"
    host.wait_for_unit(unit)
    publisher = host.succeed(f"systemctl show -p MainPID --value {unit}").strip()
    read = f"journalctl -u {unit} _PID={publisher} -o cat | grep '^kade1[.]'"
    host.wait_until_succeeds(read)
    ticket = host.succeed(f"{read} | tail -n1").strip()
    for machine in devices.values():
        machine.succeed(f"echo {shlex.quote(ticket)} > /tmp/{name}.ticket")


def api(name, action):
    return f"KADE_IDENTITY_FILE=/tmp/{name}.key kade peer api {action} < /tmp/{name}.ticket"


for name, byte in [("alice", "a"), ("bob", "b")]:
    save_ticket(name)
    devices[name].succeed(
        f"umask 077 && printf '%s' {shlex.quote(byte * 32)} > /tmp/{name}.key",
    )

with subtest("device policy applies to SSH authorization and discovery"):
    policy = json.loads(host.succeed("kade server device-policy --json"))
    checks.assertEqual(policy, {
        "managed_by": "Operations",
        "allow_remote_access": True,
        "allow_pairing": False,
        "allow_public_discovery": False,
    })
    host.succeed("test ! -L /etc/kade/device-policy.json")
    host.succeed("su -s /bin/sh alice -c 'test ! -w /etc/kade/device-policy.json'")
    host.wait_for_unit("kade-workspace-localonly.service")
    host.fail("systemctl cat kade-peer-localonly.service")
    device_id = desk.succeed("KADE_IDENTITY_FILE=/tmp/alice.key kade peer id").strip()
    for action in ("invite", f"bootstrap {device_id}"):
        error = host.fail(f"kade peer {action} 2>&1")
        checks.assertIn("Operations disables device pairing", error)
    error = host.fail(f"echo {device_id} | kade peer api catalog 2>&1")
    checks.assertIn("Operations disables public address discovery", error)

run_identity = shlex.quote(
    json.dumps(
        {"op": "terminal.run", "request_id": "1" * 32, "argv": ["/run/current-system/sw/bin/id", "-un"], "cwd": "/tmp", "wait": True}
    )
)

with subtest("each device runs commands as its authorized Linux user"):
    for name in ["alice", "bob"]:
        reply = json.loads(devices[name].succeed(api(name, f"request {run_identity}")))
        checks.assertEqual(reply["code"], 0, f"Failed to read the user name for {name}")
        capture = shlex.quote(json.dumps({"op": "terminal.capture", "terminal": reply["records"][0]["process"]}))
        output = json.loads(devices[name].succeed(api(name, f"request {capture}")))
        checks.assertEqual(bytes(output["output"]).decode().strip(), name)

with subtest("a device cannot open another account's catalog"):
    for device, account in [("alice", "bob"), ("bob", "alice")]:
        error = devices[device].fail(
            f"KADE_IDENTITY_FILE=/tmp/{device}.key kade peer api catalog < /tmp/{account}.ticket 2>&1"
        )
        checks.assertIn("device not allowed", error)
    host.succeed("su -s /bin/sh alice -c 'test ! -x /run/kade-workspace-bob'")
    host.succeed("su -s /bin/sh bob -c 'test ! -x /var/lib/kade-workspace-alice'")

with subtest("publisher restart preserves the owner's session"):
    session = {"id": "0123456789abcdef0123456789abcdef", "name": "Release"}
    create = shlex.quote(json.dumps({"op": "session.create", **session}))
    desk.succeed(api("alice", f"request {create}"))
    workspace_pid = "systemctl show -p MainPID --value kade-workspace-alice"
    alice_pid = host.succeed(workspace_pid)
    host.succeed("systemctl restart kade-peer-alice.service")
    save_ticket("alice")

    checks.assertEqual(host.succeed(workspace_pid), alice_pid, "Alice's workspace restarted")
    checks.assertIn(session, json.loads(desk.succeed(api("alice", "catalog")))["sessions"])
    checks.assertNotIn(session, json.loads(laptop.succeed(api("bob", "catalog")))["sessions"])

with subtest("replacing the authorized device revokes the old key and keeps the workspace"):
    desk.succeed("umask 077 && printf '%s' " + "c" * 32 + " > /tmp/replacement.key")
    replacement = desk.succeed("KADE_IDENTITY_FILE=/tmp/replacement.key kade peer id").strip()
    unit = "kade-peer-alice.service"
    override = f"/run/systemd/system/{unit}.d"
    host.succeed(
        f"mkdir -p {override} && "
        f"{{ echo '[Service]'; echo 'ExecStart='; "
        f"systemctl cat {unit} | sed -n '/^ExecStart=/s/{device_id}/{replacement}/p'; "
        f"}} > {override}/grants.conf"
    )
    host.succeed(f"systemctl daemon-reload && systemctl restart {unit}")
    save_ticket("alice")
    error = desk.fail(api("alice", "catalog") + " 2>&1")
    checks.assertIn("device not allowed", error)
    desk.succeed("mv /tmp/replacement.key /tmp/alice.key")
    catalog = json.loads(desk.succeed(api("alice", "catalog")))
    checks.assertIn(session, catalog["sessions"])
    checks.assertEqual(host.succeed(workspace_pid), alice_pid)

with subtest("a remote denial takes effect on the next connection"):
    path = "/etc/kade/device-policy.json"
    disabled = shlex.quote(json.dumps({"allow_remote_access": False}))
    host.succeed(f"cp {path} /tmp/original-policy && echo {disabled} > {path}")
    try:
        desk.fail(api("alice", "catalog"))
        host.succeed("systemctl is-active kade-workspace-alice")
    finally:
        host.succeed(f"cat /tmp/original-policy > {path}")
    desk.succeed(api("alice", "catalog"))

with subtest("PAM denies expired accounts at workspace and publisher startup"):
    for user, unit in [("bob", "kade-peer-bob"), ("localonly", "kade-workspace-localonly")]:
        host.succeed(f"chage -E 1970-01-02 {user}")
        try:
            host.fail(f"systemctl restart {unit}")
            host.wait_until_succeeds(f"systemctl is-failed {unit}")
            status = host.succeed(f"systemctl show -p ExecMainStatus --value {unit}").strip()
            checks.assertEqual(status, "224")
            host.succeed("systemctl is-active kade-workspace-bob")
            desk.succeed(api("alice", "catalog"))
        finally:
            host.succeed(f"chage -E -1 {user} && systemctl start {unit}")
        host.wait_for_unit(f"{unit}.service")
    save_ticket("bob")
    laptop.succeed(api("bob", "catalog"))
