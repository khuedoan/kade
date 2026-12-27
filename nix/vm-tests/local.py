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

with subtest("require confirmation before uploading and installing over SSH"):
    host.wait_for_unit("sshd.service")
    source_ssh = f"/home/{installer}/.ssh"
    target_ssh = f"/home/{remote}/.ssh"
    host.succeed(
        f"install -d -m700 -o {installer} {source_ssh}",
        f"install -d -m700 -o {remote} {target_ssh}",
        account_command(
            installer, "ssh-keygen", "-q", "-t", "ed25519", "-N", "",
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
        installer, "sh", "-c",
        f"umask 077 && printf %s {ssh_config} > {source_ssh}/config "
        f"&& echo {known_host} > {source_ssh}/known_hosts",
    ))

    destination = f"ssh://{remote}@127.0.0.1"
    upload_cli = account_command(installer, "kade", deadline=3 * timeout)
    install = f"{upload_cli} server install {destination} --binary /run/current-system/sw/bin/kade"
    remote_unit = f"/home/{remote}/.config/systemd/user/{unit}"
    uploaded = f"/home/{remote}/.kade-ssh/kade"
    denied = host.fail(f"{install} </dev/null 2>&1")
    checks.assertIn("Use --yes to confirm SSH service setup", denied)
    host.fail(f"test -e {uploaded}", f"test -e {remote_unit}")

    host.succeed(f"{install} --yes")
    before = workspace_ready(remote)
    host.succeed(f"loginctl show-user -p Linger {remote} | grep -Fx Linger=yes")
    host.succeed(f"cmp /run/current-system/sw/bin/kade {uploaded}")
    publisher = "kade-workspace-publisher.service"
    publisher_unit = f"/home/{remote}/.config/systemd/user/{publisher}"
    host.fail(f"test -e {publisher_unit}")

with subtest("replace an SSH upload only when the service and workspace are stopped"):
    original = "/run/current-system/sw/bin/kade"
    updated = f"/home/{installer}/kade-ssh-updated"
    wrong = "/tmp/kade-ssh-wrong"
    host.succeed(
        f"cp {original} {updated} && printf updated >> {updated}",
        f"cp {original} {wrong} && printf wrong >> {wrong}",
        f"! cmp -s {original} {updated}",
    )
    upload = f"{upload_cli} server install {destination} --binary {updated} --user"
    upgrade = f"{upload} --replace-binary {original}"
    denied = host.fail(f"{upload} --yes 2>&1")
    checks.assertIn("A different Kade executable is already installed", denied)
    denied = host.fail(f"{upgrade} --yes 2>&1")
    checks.assertIn("Stop the Kade user service", denied)
    checks.assertEqual(workspace_ready(remote)["epoch"], before["epoch"])
    host.succeed(f"cmp {original} {uploaded}")

    host.succeed(f"{local_cli} server uninstall {destination} --yes")
    remote_status = account_command(remote, "kade", "server", "status")
    checks.assertEqual(json.loads(host.succeed(remote_status))["state"], "offline")
    host.succeed(f"test ! -e {remote_unit} && test ! -L {remote_unit}")
    denied = host.fail(f"{upload} --replace-binary {wrong} --yes 2>&1")
    checks.assertIn("does not match --replace-binary", denied)
    host.succeed(f"cmp {original} {uploaded}")

    remote_systemctl = account_command(remote, "systemctl", "--user")
    host.succeed(account_command(
        remote, "systemd-run", "--user", "--collect", f"--unit={unit}",
        "/run/current-system/sw/bin/sleep", "infinity",
    ))
    denied = host.fail(f"{upgrade} --yes 2>&1")
    checks.assertIn(f"Refusing to change {unit}", denied)
    host.succeed(f"{remote_systemctl} is-active {unit}", f"cmp {original} {uploaded}")
    host.succeed(f"{remote_systemctl} stop {unit}")
    host.wait_until_succeeds(
        f"{remote_systemctl} show -p LoadState {unit} | grep -Fx LoadState=not-found",
        timeout=timeout,
    )

    remote_cli = account_command(remote, "kade")
    host.succeed(f"{remote_cli} server start")
    detached = json.loads(host.succeed(f"{remote_cli} server check"))
    denied = host.fail(f"{upgrade} --yes 2>&1")
    checks.assertIn("Stop the Kade workspace", denied)
    checks.assertEqual(json.loads(host.succeed(f"{remote_cli} server check"))["epoch"], detached["epoch"])
    host.succeed(f"cmp {original} {uploaded}", f"{remote_cli} server stop")

with subtest("recover an SSH upgrade after systemd cannot enable the service"):
    wants = f"/home/{remote}/.config/systemd/user/default.target.wants"
    host.succeed(account_command(
        remote, "sh", "-c",
        f"if [ -d {wants} ]; then mv {wants} {wants}.saved; fi; printf blocked > {wants}",
    ))
    failed = host.fail(f"{upgrade} --yes 2>&1")
    checks.assertIn("systemctl failed", failed)
    checks.assertIn("Previous Kade executable saved", failed)
    backup = f"/home/{remote}/.kade-ssh/backup.*/kade"
    host.succeed(f"cmp {original} {backup}", f"cmp {updated} {uploaded}")
    host.succeed(f"grep -Fx blocked {wants}")
    host.succeed(account_command(
        remote, "sh", "-c",
        f"rm {wants}; if [ -d {wants}.saved ]; then mv {wants}.saved {wants}; fi",
    ))

    host.succeed(f"{upgrade} --yes")
    after = workspace_ready(remote)
    checks.assertNotEqual(after["epoch"], before["epoch"])
    host.succeed(f"{upgrade} --yes", f"cmp {original} {backup}", f"cmp {updated} {uploaded}")
    checks.assertEqual(workspace_ready(remote)["epoch"], after["epoch"])

    host.succeed(f"{remote_systemctl} stop {unit}")
    restore = f"{install} --replace-binary {updated} --user --yes"
    host.succeed(restore, f"cmp {original} {uploaded}")
    workspace_ready(remote)

with subtest("pair from the uploaded executable and save a label for the installer"):
    label = "SSH test host"
    pair = f"{local_cli} server install {destination} --label {shlex.quote(label)} --user"
    for _ in range(2):
        host.succeed(f"{pair} --yes")
    device = host.succeed(f"{local_cli} peer id").strip()
    key = host.succeed(account_command(remote, uploaded, "peer", "id")).strip()
    grants = host.succeed(account_command(remote, uploaded, "peer", "devices"))
    checks.assertEqual(grants.splitlines().count(device), 1)
    saved = json.loads(host.succeed(f"{local_cli} hosts --json"))
    checks.assertIn({"label": label, "key": key, "source": "local"}, saved)
    via_label = json.loads(host.succeed(f"{local_cli} --server {shlex.quote(label)} api catalog"))
    checks.assertEqual(via_label["epoch"], workspace_ready(remote)["epoch"])
    host.wait_for_unit(publisher, user=remote, timeout=timeout)
    host.succeed(f"{remote_systemctl} is-enabled {publisher} | grep -Fx enabled")
    host.succeed(
        f"readlink -f /proc/$({remote_systemctl} show -p MainPID --value {publisher})/exe"
        f" | grep -Fx {uploaded}"
    )


source_file = "/tmp/kade-named-upload.txt"
inbox = f"/home/{remote}/incoming %h ' \""
second_inbox = f"/home/{remote}/another inbox"


def named_upload(directory):
    return account_command(installer, "kade", "cp", source_file, f"{label}:{directory}/")


def require_upload_grant(directory):
    denied = host.fail(f"{named_upload(directory)} 2>&1")
    checks.assertIn("The publisher has no upload grant for this destination", denied)
    checks.assertIn("kade server install ssh://USER@HOST --label LABEL --write-dir DIR", denied)


with subtest("grant named uploads through the installed publisher only after consent"):
    host.succeed(
        f"printf 'managed publisher copy' > {source_file}",
        f"install -d -m700 -o {remote} {shlex.join([inbox, second_inbox])}",
        account_command(installer, "kade", "cp", source_file, f"{label}:"),
    )
    require_upload_grant(inbox)
    nested = f"{second_inbox}/site/static"
    host.succeed(account_command(remote, "mkdir", "-p", nested))
    build = f"/home/{remote}/build"
    shared = f"/home/{remote}/shared project"
    alias = f"/home/{installer}/out"
    host.succeed(
        account_command(remote, "mkdir", build, shared),
        account_command(remote, "chmod", "0775", shared),
        account_command(installer, "ln", "-s", "/tmp", alias),
    )
    grant = shlex.join([
        "--write-dir", inbox, "--write-tree", second_inbox,
        "--write-dir", build, "--write-group-tree", shared,
    ])
    original_unit = host.succeed(f"cat {publisher_unit}")
    denied = host.fail(f"{pair} {grant} </dev/null 2>&1")
    checks.assertIn("Use --yes to confirm SSH service setup", denied)
    checks.assertEqual(host.succeed(f"cat {publisher_unit}"), original_unit)
    report = json.loads(host.succeed(f"{pair} {grant} --yes --json"))
    checks.assertEqual(report["status"], "installed")
    host.succeed(named_upload(inbox), named_upload(second_inbox))
    host.succeed(account_command(
        installer, "kade", "cp", "--follow-parents", f"{alias}/kade-named-upload.txt", f"{label}:{shared}/"
    ))
    host.succeed(f"cmp {source_file} {shlex.quote(shared + '/kade-named-upload.txt')}")
    host.succeed(f"cmp {source_file} {shlex.quote(inbox + '/kade-named-upload.txt')}")
    host.succeed(f"cmp {source_file} {shlex.quote(second_inbox + '/kade-named-upload.txt')}")
    host.succeed(named_upload(nested))
    host.succeed(f"cmp {source_file} {shlex.quote(nested + '/kade-named-upload.txt')}")
    checks.assertEqual(workspace_ready(remote)["epoch"], via_label["epoch"])
    granted_unit = host.succeed(f"cat {publisher_unit}")
    checks.assertEqual(
        original_unit.split("--service-port ")[1].split()[0],
        granted_unit.split("--service-port ")[1].split()[0],
    )

    invalid = shlex.join(["--write-dir", inbox, "--write-dir", f"/home/{remote}/missing"])
    denied = host.fail(f"{pair} {invalid} --yes 2>&1")
    checks.assertIn("Could not enable the workspace publisher", denied)
    checks.assertEqual(host.succeed(f"cat {publisher_unit}"), granted_unit)
    host.succeed(f"{pair} --yes", named_upload(inbox), named_upload(second_inbox))
    checks.assertEqual(host.succeed(f"cat {publisher_unit}"), granted_unit)

with subtest("use the saved host after Linux boots with SSH access removed"):
    remote_manager = f"user@{user_ids[remote]}.service"
    saved_catalog = f"{local_cli} --server {shlex.quote(label)} api catalog"
    remote_grants = account_command(remote, uploaded, "peer", "devices")
    authorized_keys = f"{target_ssh}/authorized_keys"
    boot_id = "cat /proc/sys/kernel/random/boot_id"
    previous_boot = host.succeed(boot_id)
    checks.assertEqual(json.loads(workspace("server", "check"))["epoch"], packaged_workspace)
    host.succeed(account_command(remote, "rmdir", build))
    host.succeed(f"mv {authorized_keys} {authorized_keys}.saved")
    try:
        host.shutdown()
        host.start()
        host.wait_for_console_text(r"Started backdoor\.service", timeout=timedelta(minutes=15))
        checks.assertNotEqual(host.succeed(boot_id), previous_boot)
        host.wait_for_unit(remote_manager, timeout=timeout)
        restarted = workspace_ready(remote)
        checks.assertNotEqual(restarted["epoch"], via_label["epoch"])
        host.wait_for_unit(publisher, user=remote, timeout=timeout)
        checks.assertEqual(json.loads(host.succeed(saved_catalog))["epoch"], restarted["epoch"])
        checks.assertEqual(host.succeed(remote_grants).splitlines(), [device])
        checks.assertIn("unavailable", host.fail(f"{named_upload(build)} 2>&1"))
        host.succeed(named_upload(inbox), named_upload(second_inbox), named_upload(nested), named_upload(shared))
        host.succeed(account_command(remote, "mkdir", build), named_upload(build))
        host.succeed(f"cmp {source_file} {shlex.quote(build + '/kade-named-upload.txt')}")
    finally:
        host.succeed(f"mv {authorized_keys}.saved {authorized_keys}")
    host.wait_for_unit("sshd.service")
    host.wait_for_unit("kade-workspace-dev.service")
    host.wait_until_succeeds("test -S /run/kade-workspace-dev/tty.sock")
    packaged_workspace = json.loads(workspace("server", "check"))["epoch"]

with subtest("restart the publisher with the updated executable and keep its grants"):
    host.succeed(f"{remote_systemctl} stop {unit}")
    host.fail(f"{remote_systemctl} is-active {publisher}")
    host.succeed(f"{upgrade} --yes")
    current = workspace_ready(remote)
    host.wait_for_unit(publisher, user=remote, timeout=timeout)
    host.succeed(f"cmp {updated} {uploaded}")
    checks.assertEqual(json.loads(host.succeed(saved_catalog))["epoch"], current["epoch"])
    checks.assertEqual(host.succeed(remote_grants).splitlines(), [device])
    host.succeed(named_upload(inbox), named_upload(second_inbox), named_upload(nested))

with subtest("revoke a named upload grant without revoking device access"):
    host.succeed(f"{pair} {shlex.join(['--write-dir', second_inbox])} --yes")
    checks.assertIn("--write-tree", host.fail(f"{named_upload(nested)} 2>&1"))
    require_upload_grant(inbox)
    host.succeed(named_upload(second_inbox))
    host.succeed(f"{pair} --clear-write-dirs --yes")
    require_upload_grant(second_inbox)
    host.succeed(account_command(installer, "kade", "cp", source_file, f"{label}:"))
    checks.assertEqual(json.loads(host.succeed(saved_catalog))["epoch"], current["epoch"])
    checks.assertEqual(host.succeed(remote_grants).splitlines(), [device])
    host.succeed(f"cmp {source_file} {shlex.quote(inbox + '/kade-named-upload.txt')}")

with subtest("keep the saved device revoked across restarts and remove only Kade startup"):
    host.succeed(account_command(remote, uploaded, "peer", "revoke", device))
    host.succeed(f"systemctl restart {remote_manager}")
    workspace_ready(remote)
    host.wait_for_unit(publisher, user=remote, timeout=timeout)
    checks.assertEqual(host.succeed(remote_grants).strip(), "")
    checks.assertIn("device not allowed", host.fail(f"{saved_catalog} 2>&1"))

    for _ in range(2):
        host.succeed(f"{local_cli} server uninstall {destination} --yes")
    host.fail(f"{remote_systemctl} is-active {publisher}", f"{remote_systemctl} is-enabled {publisher}")
    host.succeed(f"test ! -e {publisher_unit} && test ! -L {publisher_unit}", f"cmp {updated} {uploaded}")
    host.succeed(f"loginctl show-user -p Linger {remote} | grep -Fx Linger=yes")
    checks.assertEqual(host.succeed(remote_grants).strip(), "")

with subtest("a signed channel installs a fresh host and connects by its saved label"):
    channel_ssh = f"/home/{channel_user}/.ssh"
    feed = "/var/lib/kade-test-feed"
    host.succeed(
        f"install -d -m700 -o {channel_user} {channel_ssh}",
        f"install -m600 -o {channel_user} {source_ssh}/id_ed25519.pub {channel_ssh}/authorized_keys",
        f"install -d {feed}",
        f"cp -r /etc/kade-test-feed/. {feed}/",
        f"chmod u+w {feed}/stable",
    )
    signed_cli = account_command(installer, "kade-channel-test", deadline=3 * timeout)
    fresh = f"ssh://{channel_user}@127.0.0.1"
    install_channel = f"{signed_cli} server install {fresh} --channel stable --label 'Channel VM' --user --yes"
    executable = f"/home/{channel_user}/.kade-ssh/kade"
    host.fail(f"test -e {executable}")
    host.succeed(install_channel)
    first_run = workspace_ready(channel_user)["epoch"]
    channel_catalog = f"{local_cli} --server 'Channel VM' api catalog"
    checks.assertEqual(json.loads(host.succeed(channel_catalog))["epoch"], first_run)
    host.succeed(f"cmp /run/current-system/sw/bin/kade {executable}", install_channel)
    checks.assertEqual(json.loads(host.succeed(channel_catalog))["epoch"], first_run)
    authorized = host.succeed(account_command(channel_user, executable, "peer", "devices"))
    checks.assertEqual(authorized.splitlines().count(device), 1)

with subtest("a signed channel upgrades a stopped host without the previous executable"):
    cpu = host.succeed("uname -m").strip()
    target = f"linux-host-{cpu}.json"
    offer = f"{feed}/stable/{target}"
    upload = f"{signed_cli} server install {fresh} --channel stable --user"
    channel_systemctl = account_command(channel_user, "systemctl", "--user")
    previous_release = f"{feed}/releases/2/{target}"
    next_release = f"{feed}/releases/3/{target}"
    previous = json.loads(json.loads(host.succeed(f"cat {previous_release}"))["payload"])
    current = json.loads(json.loads(host.succeed(f"cat {next_release}"))["payload"])
    checks.assertEqual((previous["sequence"], current["sequence"]), (2, 3))
    checks.assertNotEqual(previous["sha256"], current["sha256"])
    receipt = f"/home/{channel_user}/.kade-ssh/release.{previous['sha256']}.json"
    artifact = f"{feed}/artifacts/{current['sha256']}"
    host.succeed(f"install -m644 {next_release} {offer}")

    denied = host.fail(f"{upload} </dev/null 2>&1")
    checks.assertIn("Use --yes to confirm SSH service setup", denied)
    denied = host.fail(f"{upload} --yes 2>&1")
    checks.assertIn("Stop the Kade user service", denied)
    checks.assertEqual(workspace_ready(channel_user)["epoch"], first_run)
    host.succeed(f"cmp /run/current-system/sw/bin/kade {executable}")

    host.succeed(f"{channel_systemctl} stop {unit}")
    host.succeed(account_command(channel_user, "sh", "-c", f"printf invalid > {receipt}"))
    invalid = json.loads(host.fail(f"{upload} --yes --json 2>/dev/null"))
    checks.assertEqual(invalid["status"], "failed")
    checks.assertEqual(invalid["reason"], "release_record_invalid")
    host.succeed(f"cmp /run/current-system/sw/bin/kade {executable}")
    host.succeed(account_command(channel_user, "sh", "-c", f"cat {previous_release} > {receipt}"))

    host.succeed(f"{upload} --yes")
    upgraded = workspace_ready(channel_user)["epoch"]
    checks.assertNotEqual(upgraded, first_run)
    backup = f"/home/{channel_user}/.kade-ssh/backup.*/kade"
    host.succeed(
        f"cmp {artifact} {executable}",
        f"cmp /run/current-system/sw/bin/kade {backup}",
        f"{upload} --yes",
    )
    checks.assertEqual(workspace_ready(channel_user)["epoch"], upgraded)

    host.succeed(f"install -m644 {previous_release} {offer}")
    denied = host.fail(f"{upload} --yes 2>&1")
    checks.assertIn("does not offer a newer release", denied)
    host.succeed(f"cmp {artifact} {executable}")
    checks.assertEqual(workspace_ready(channel_user)["epoch"], upgraded)
    host.succeed(f"{local_cli} server uninstall {fresh} --yes")

checks.assertEqual(json.loads(workspace("server", "check"))["epoch"], packaged_workspace)
