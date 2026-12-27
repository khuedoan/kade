"""Operate two independent Wayland desktops against two Iroh hosts."""

from base64 import b64decode
from datetime import timedelta
import json
from pathlib import Path
import re
from shlex import quote
import time
from unittest import TestCase

checks = TestCase()
clients = {"desk": desk, "laptop": laptop}
servers = {"studio": studio, "forge": forge}

# Concurrent cold boots can exhaust the guest device timeout on emulated CPUs.
for node in (*clients.values(), *servers.values()):
    node.start()
    node.wait_for_console_text(r"Started backdoor\.service", timeout=timedelta(minutes=15))

tickets = {}
ids = {}
runtime = "/run/kade-test"
device = "KADE_IDENTITY_FILE=/home/dev/device.key"

device_command = f"runuser -u dev -- env {device} timeout 45 kade"
peer_command = f"{device_command} peer"
cli = "runuser -u dev -- env KADE_SOCKET=/run/kade-workspace-dev/tty.sock kade "


def peer(machine, command, server="studio"):
    return machine.succeed(
        f"{peer_command} {command} < /tmp/{server}.ticket"
    ).strip()


def catalog(machine, server="studio"):
    return json.loads(peer(machine, "api catalog", server))


with subtest("connect each device to both publishers"):
    for name, server in servers.items():
        server.wait_for_unit("kade-peer-dev.service")
        read = "journalctl -u kade-peer-dev -o cat | grep '^kade1[.]'"
        server.wait_until_succeeds(read, timeout=timedelta(seconds=30))
        tickets[name] = server.succeed(f"{read} | tail -1").strip()
        ids[name] = server.succeed(
            "runuser -u dev -- env KADE_IDENTITY_FILE=/var/lib/kade-workspace-dev/peer.key kade peer id"
        ).strip()

    if ids["studio"] == ids["forge"]:
        raise AssertionError("Studio and Forge advertised the same publisher ID")

    for machine, byte in [(desk, "a"), (laptop, "b")]:
        machine.succeed(
            f"printf %s {byte * 32} > /home/dev/device.key",
            "chmod 600 /home/dev/device.key && chown dev /home/dev/device.key",
        )
        for name, ticket in tickets.items():
            machine.succeed(f"echo {quote(ticket)} > /tmp/{name}.ticket")
            checks.assertEqual(catalog(machine, name)["host_name"], name)

def gui(machine, command):
    return f"runuser -u dev -- env XDG_RUNTIME_DIR={runtime} WAYLAND_DISPLAY={display[machine.name]} {command}"


def keys(machine, args):
    machine.succeed(gui(machine, f"wtype {args}"))


selection = "353b45"
accent = "61afef"


def palette(machine, name):
    keys(machine, "-M alt -k p -m alt")
    wait_for_color(machine, selection)
    keys(machine, f"-d 8 {quote(name)}")
    wait_for_color(machine, selection)
    keys(machine, "-k Return")
    wait_for_color(machine, selection, visible=False)


def shell(machine, command):
    keys(machine, f"-d 6 {quote(command)} -s 60 -k Return")


display = {}
with subtest("open two hosts in a single native window on each desktop"):
    for name, machine in clients.items():
        trusted = ",".join(f"['iroh:{value}']='{name}'" for value in ids.values())
        config = (
            "return {theme={mode='dark',dark={"
            f"selection='#{selection}',accent='#{accent}'"
            "}},"
            "workspace={sidebar_open=true,client_control={" + trusted + "}}}"
        )
        machine.succeed(
            f"install -d -m700 -o dev {runtime} /home/dev/.config/kade",
            f"echo {quote(config)} > /home/dev/.config/kade/config.lua",
            f"systemd-run --unit=compositor --uid=dev --setenv=PATH=$PATH env XDG_RUNTIME_DIR={runtime} "
            "WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman sway -c /etc/sway-test.conf",
        )
        machine.wait_until_succeeds(f"test -S {runtime}/wayland-[0-9]", timeout=timedelta(seconds=20))
        display[name] = machine.succeed(f"basename $(find {runtime} -type s -name 'wayland-*')").strip()

        start = (
            f"systemd-run --uid=dev --setenv=PATH=$PATH --setenv=XDG_RUNTIME_DIR={runtime} "
            f"--setenv=WAYLAND_DISPLAY={display[name]}"
        )
        sway = f"swaymsg -s {runtime}/sway-ipc.*.sock -r -t"

        # Keep a keyboard on the headless seat. Otherwise Sway removes it between commands,
        # and a slow client can miss the next batch of keys while it binds a new keyboard.
        machine.succeed(f"{start} --unit=keyboard /bin/sh -c 'sleep infinity | wtype -k Escape -'")
        machine.wait_until_succeeds(
            gui(machine, f"{sway} get_inputs") + """ | jq -e 'any(.[]; .type == "keyboard")'""",
            timeout=timedelta(seconds=20),
        )

        machine.succeed(
            f"{start} --unit=desktop env XDG_SESSION_TYPE=wayland LIBGL_ALWAYS_SOFTWARE=1 {device} "
            "kade-desktop --iroh $(cat /tmp/studio.ticket) --iroh $(cat /tmp/forge.ticket)"
        )
        machine.wait_until_succeeds(
            gui(machine, f"{sway} get_tree")
            + """ | jq -e '[.. | objects | select(.app_id == "dev.kade")] | length == 1'""",
            timeout=timedelta(minutes=5),
        )

        for server in servers.values():
            server.wait_until_succeeds(
                cli + f"client list | grep -Fx '\"{name}\"'", timeout=timedelta(seconds=25)
            )


def color_visible(machine, color, origin):
    sample = gui(machine, f"grim -t ppm -g '{origin} 100x120' -")
    ppm = b64decode(machine.succeed(sample + " | base64 -w0"))
    header = re.match(rb"P6\s+100\s+120\s+255\s", ppm)
    if header is None:
        raise AssertionError(f"Invalid 100x120 PPM header from {machine.name} at {origin}: {ppm[:32]!r}")

    rgb = ppm[header.end():]
    row_bytes = 100 * 3
    checks.assertEqual(len(rgb), row_bytes * 120, f"Invalid PPM length from {machine.name} at {origin}")

    run = bytes.fromhex(color) * 5
    for start in range(0, len(rgb), row_bytes):
        row = rgb[start : start + row_bytes]
        if any(row.startswith(run, offset) for offset in range(0, row_bytes, 3)):
            return True
    return False


def wait_for_color(machine, color, visible=True, *, origin="590,100"):
    deadline = time.monotonic() + 45
    while color_visible(machine, color, origin) != visible:
        if time.monotonic() >= deadline:
            change = "appear" if visible else "disappear"
            raise TimeoutError(f"Timed out waiting for #{color} to {change} on {machine.name} at {origin}")
        time.sleep(0.2)


with subtest("answer a host Lua prompt on one device and dismiss it on both"):
    for machine in clients.values():
        wait_for_color(machine, selection, visible=False)
    lua = "print(kade.ui.choose('Target', {'Linux', 'macOS'}))"
    ask = "KADE_SOCKET=/run/kade-workspace-dev/tty.sock kade lua -e " + quote(lua)
    studio.succeed(
        "systemd-run --unit=prompt --uid=dev --setenv=PATH=$PATH /bin/sh -c "
        + quote(ask + " > /tmp/answer")
    )
    for machine in clients.values():
        wait_for_color(machine, selection)
    keys(laptop, "-k Down -k Return")
    studio.wait_until_succeeds("grep -Fx macOS /tmp/answer", timeout=timedelta(seconds=10))
    for machine in clients.values():
        wait_for_color(machine, selection, visible=False)


control_status = cli + "block control main status"


def status():
    return json.loads(studio.succeed(control_status))


def expect_status(owner, waiting):
    deadline = time.monotonic() + 20
    while True:
        observed = status()

        controller = observed["controller"]
        if owner != "-" and controller and controller["kind"] == "explicit":
            attachments.setdefault(owner, controller["attachment"])
        if waiting != "-" and len(observed["waiting"]) == 1:
            attachments.setdefault(waiting, observed["waiting"][0])

        wanted = dict(
            controller=None if owner == "-" else dict(kind="explicit", attachment=attachments.get(owner)),
            waiting=[] if waiting == "-" else [attachments.get(waiting)],
        )
        if observed == wanted:
            checks.assertEqual(len(set(attachments.values())), len(attachments), "Duplicate attachment ID")
            return

        if time.monotonic() >= deadline:
            kind = controller["kind"] if controller else "none"
            raise TimeoutError(
                f"Expected owner={owner} waiting={waiting}, "
                f"got controller={kind} with {len(observed['waiting'])} waiting attachments"
            )
        time.sleep(0.1)


with subtest("check each desktop claim, queue change and shell handoff"):
    attachments = {}
    trace = Path("@controlTrace@").read_text().splitlines()
    checks.assertGreaterEqual(len(trace), 2, "The trace must identify both attachments")

    for index, line in enumerate(trace):
        actor, command, owner, waiting = line.split()
        palette(clients[actor], command + " pane control")
        expect_status(owner, waiting)
        if waiting != "-":
            shell(clients[waiting], "touch /tmp/blocked")

        if owner != "-":
            shell(clients[owner], f"echo $$ > /tmp/pid-{index}")
            studio.wait_until_succeeds(f"test -s /tmp/pid-{index}", timeout=timedelta(seconds=10))
            studio.succeed(f"cmp /tmp/pid-0 /tmp/pid-{index}")
        studio.fail("test -e /tmp/blocked")

with subtest("switch one desktop to a second host and keep the other desktop on the first"):
    palette(desk, "Next host")
    shell(desk, "echo $$ > /tmp/on-forge")
    forge.wait_until_succeeds("test -s /tmp/on-forge", timeout=timedelta(seconds=12))
    studio.fail("test -e /tmp/on-forge")
    error = studio.fail(cli + "client do window.new --client desk 2>&1")
    checks.assertIn("Select this host", error)

    palette(laptop, "Take pane control")
    shell(laptop, "echo $$ > /tmp/on-studio")
    studio.wait_until_succeeds("cmp /tmp/pid-0 /tmp/on-studio", timeout=timedelta(seconds=12))
    forge.fail("test -e /tmp/on-studio")

with subtest("preview a relative path on the second host and return to the same shell"):
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" width="160" height="160">'
        '<rect width="160" height="160" fill="#14cf7b"/></svg>'
    )
    forge.succeed("mkdir /tmp/art", f"echo {quote(svg)} > /tmp/art/forge.svg")
    for machine in [desk, studio]:
        machine.fail("test -e /tmp/art/forge.svg")
    shell(desk, r"cd /tmp/art && printf '\033[2J\033[5;1H\033[48;2;46;95;180m%-80s\033[0m\n' ./forge.svg")
    wait_for_color(desk, "2e5fb4")
    keys(desk, "-M alt -M shift -k q -m shift -m alt")
    wait_for_color(desk, "14cf7b", origin="640,300")
    keys(desk, "-k Escape")
    wait_for_color(desk, "2e5fb4")
    shell(desk, "echo $$ > /tmp/after-preview")
    forge.wait_until_succeeds("cmp /tmp/on-forge /tmp/after-preview", timeout=timedelta(seconds=10))
    palette(desk, "Previous host")


with subtest("forward a private web service and return traffic over a reverse forward"):
    studio.succeed(
        "install -d /tmp/site && echo published > /tmp/site/build",
        "systemd-run --unit=web --uid=dev --setenv=PATH=$PATH python3 -m http.server 8080 --bind 127.0.0.1 -d /tmp/site",
    )
    for service, command in [("forward", "forward 8080 18080"), ("reverse", "reverse 8081 18080")]:
        desk.succeed(
            f"systemd-run --unit={service} --uid=dev --setenv=PATH=$PATH env {device} "
            f"/bin/sh -c 'exec kade peer {command} < /tmp/studio.ticket'"
        )
    for machine, port in [(desk, 18080), (studio, 8081)]:
        machine.wait_until_succeeds(
            f"curl -fsS --max-time 3 http://127.0.0.1:{port}/build | grep -Fx published",
            timeout=timedelta(seconds=20),
        )
    desk.succeed("systemctl stop reverse forward")
    studio.wait_until_fails(
        "curl -fsS --max-time 3 http://127.0.0.1:8081/build", timeout=timedelta(seconds=10)
    )
    desk.fail("curl -fsS --max-time 3 http://127.0.0.1:18080/build")


def paste_file(response):
    keys(desk, "-M ctrl -M shift -k v -m shift -m ctrl")
    wait_for_color(desk, accent, origin="760,350")
    keys(desk, response)
    wait_for_color(desk, accent, visible=False, origin="760,350")


with subtest("cancel and confirm a file paste, then open the remote copy on the second desktop"):
    palette(desk, "Take pane control")
    desk.succeed("echo 'release notes' > /tmp/notes.txt")
    desk.succeed(
        "printf %s file:///tmp/notes.txt | " + gui(desk, "wl-copy --type text/uri-list >/dev/null 2>&1")
    )
    keys(desk, "'echo '")
    paste_file("-k Escape")
    studio.fail(cli + "capture main | grep notes.txt")

    paste_file("-M ctrl -k Return -m ctrl")
    studio.wait_until_succeeds(cli + "capture main | grep notes.txt", timeout=timedelta(seconds=12))
    keys(desk, "' > /tmp/received' -k Return")
    studio.wait_until_succeeds("test -s /tmp/received", timeout=timedelta(seconds=10))

    remote = quote(studio.succeed("cat /tmp/received").strip())
    studio.succeed(f"grep -Fx 'release notes' {remote}", f"touch -a -d @3600 {remote}")
    studio.succeed(cli + f"open {remote} --client laptop")
    studio.wait_until_succeeds(f"test $(stat -c %X {remote}) -gt 3600", timeout=timedelta(seconds=10))
    keys(laptop, "-k Escape")

with subtest("upload on one computer, download on the other and preserve existing files"):
    desk.succeed("printf 'release\\000notes\\n' > '/tmp/new file.bin'")
    source = desk.succeed(
        f"{device_command} cp '/tmp/new file.bin' : < /tmp/studio.ticket"
    ).strip()
    download = f"{device_command} cp {quote(':' + source)}"
    laptop.succeed(f"{download} /tmp/copy < /tmp/studio.ticket")
    laptop.succeed("printf 'release\\000notes\\n' | cmp - /tmp/copy")

    laptop.succeed("echo existing > /tmp/existing")
    laptop.fail(f"{download} /tmp/existing < /tmp/studio.ticket")
    laptop.succeed("grep -Fx existing /tmp/existing")


def on_laptop(command):
    return laptop.succeed(f"runuser -u dev -- sh -ec {quote(command)}")


def check_download(directory):
    saved = f"{directory}/notes"
    copy = f"{download} {saved} < /tmp/studio.ticket"
    laptop.succeed(copy, copy)
    on_laptop(f"cmp /tmp/copy {saved} && echo edited > {saved}")
    laptop.fail(copy)
    on_laptop(f"grep -Fx edited {saved}")


def check_no_stages(directory):
    stages = on_laptop(f"find {directory} -name '.kade-copy-*' -print")
    checks.assertEqual(stages.strip(), "")


with subtest("download a file and a project to NFS without replacing local changes"):
    laptop.wait_for_unit("nfs-server.service")
    laptop.succeed("mkdir -p /mnt/projects && mount -t nfs4 127.0.0.1:/ /mnt/projects")
    try:
        check_download("/mnt/projects")
        studio.succeed(
            "runuser -u dev -- sh -ec 'mkdir /home/dev/project; cd /home/dev/project; "
            "echo source > main; ln -s main current'"
        )
        tree = f"{device_command} cp -rT :/home/dev/project /mnt/projects/source < /tmp/studio.ticket"
        laptop.succeed(tree, tree)
        on_laptop("test ! -e /mnt/projects/source/project")
        on_laptop(
            'cd /mnt/projects/source && grep -Fx source main && test "$(readlink current)" = main'
        )
        check_no_stages("/mnt/projects")
    finally:
        laptop.succeed("umount /mnt/projects")

with subtest("copy files and folders to Linux mounts with fixed permissions"):
    laptop.wait_for_unit("samba-smbd.service")
    laptop.succeed("mkdir -p /mnt/share")
    studio.succeed("runuser -u dev -- sh -ec 'mkdir /home/dev/sources; echo project > /home/dev/sources/main'")
    account = "uid=$(id -u dev),gid=$(id -g dev)"
    for kind, format_disk in (("vfat", "mkfs.vfat -F 32"), ("exfat", "mkfs.exfat"), ("cifs", None)):
        if format_disk:
            image = f"/tmp/{kind}.img"
            laptop.succeed(f"truncate -s 128M {image}", f"{format_disk} {image}")
            mount = f"mount -t {kind} -o loop,{account},umask=0022 {image} /mnt/share"
        else:
            mount = f"mount -t cifs -o guest,{account} //127.0.0.1/projects /mnt/share"
        laptop.succeed(mount)
        try:
            check_download("/mnt/share")
            folder_copy = f"{device_command} cp -rT :/home/dev/sources /mnt/share/src < /tmp/studio.ticket"
            laptop.succeed(folder_copy, folder_copy)
            on_laptop("grep -Fx project /mnt/share/src/main")
            check_no_stages("/mnt/share")
        finally:
            laptop.succeed("umount /mnt/share")

    laptop.succeed(f"mount -t vfat -o loop,{account},umask=0000 /tmp/vfat.img /mnt/share")
    try:
        message = laptop.fail(f"{download} /mnt/share/refused < /tmp/studio.ticket 2>&1")
        checks.assertIn("owner-only write access", message)
        laptop.succeed("test ! -e /mnt/share/refused")
        check_no_stages("/mnt/share")
    finally:
        laptop.succeed("umount /mnt/share")


def wait_for_reattachment(previous_pid):
    timeout = timedelta(seconds=12)
    start = time.monotonic()

    def reattached(last_try):
        code, output = studio.execute(cli + "terminals", timeout=timeout)
        row = re.search(r"^main[ \t]+([0-9]+)[ \t]+([0-9]+)$", output, re.M) if code == 0 else None
        count = int(row[2]) if row else None
        changed = row[1] != previous_pid if row else None
        print(f"Publisher restart {time.monotonic() - start:.3f}s attachments={count} pid_changed={changed}")

        if last_try and count != 2:
            code, output = studio.execute("timeout 2 " + control_status)
            if code == 0:
                state = json.loads(output)
                owner = (state["controller"] or {}).get("kind")
                print(f"Main controller={owner} waiting={len(state['waiting'])}")

            code, output = studio.execute("timeout 2 " + cli + "client list")
            if code == 0:
                present = [name for name in clients if json.dumps(name) in output.splitlines()]
                print(f"Registered test clients={present}")

        return count == 2

    retry(reattached, timeout=timeout)


with subtest("restart the Iroh publisher and continue typing into the same shell"):
    attached = cli + "terminals | grep -E '^main[[:space:]]+[0-9]+[[:space:]]+"
    previous_pid = studio.succeed(attached + "2$'").split()[1]
    studio.succeed("systemctl stop kade-peer-dev")
    studio.wait_until_succeeds(attached + "0$'", timeout=timedelta(seconds=10))
    studio.succeed("systemctl start kade-peer-dev")
    wait_for_reattachment(previous_pid)

    retry(lambda _: len(status()["waiting"]) == 1, timeout=timedelta(seconds=10))
    for name in clients:
        studio.wait_until_succeeds(
            cli + f"client list | grep -Fx '\"{name}\"'", timeout=timedelta(seconds=45)
        )

    shell(laptop, "touch /tmp/blocked")
    shell(desk, "echo $$ > /tmp/reconnected")
    studio.wait_until_succeeds("cmp /tmp/pid-0 /tmp/reconnected", timeout=timedelta(seconds=15))
    studio.fail("test -e /tmp/blocked")
    for machine in clients.values():
        machine.fail("journalctl -u desktop -o cat | grep 'device revoked'")

with subtest("restart the workspace service and reconnect through the publisher"):
    before = catalog(desk)
    studio.succeed("systemctl restart kade-workspace-dev")
    studio.wait_for_unit("kade-workspace-dev.service")
    studio.wait_for_unit("kade-peer-dev.service")
    after = catalog(laptop)
    checks.assertNotEqual(after["epoch"], before["epoch"])
    checks.assertEqual(after["windows"], before["windows"])


with subtest("authorize the desktop over SSH, then type into the shell after SSH closes"):
    studio.wait_for_unit("sshd.service")
    desk.succeed(
        "install -d -m700 -o dev /home/dev/.ssh",
        "runuser -u dev -- ssh-keygen -q -t ed25519 -N '' -f /home/dev/.ssh/id_ed25519",
    )
    login = desk.succeed("cat /home/dev/.ssh/id_ed25519.pub").strip()
    studio.succeed(
        "install -d -m700 -o build /home/build/.ssh",
        f"echo {quote(login)} > /home/build/.ssh/authorized_keys",
    )
    server_key = studio.succeed("cat /etc/ssh/ssh_host_ed25519_key.pub").strip()
    desk.succeed(f"echo studio {quote(server_key)} > /home/dev/.ssh/known_hosts")
    owner = "runuser -u build -- env XDG_RUNTIME_DIR=/run/user/$(id -u build) kade peer"
    build_id = studio.succeed(f"{owner} id").strip()
    desk_id = desk.succeed(f"{peer_command} id").strip()
    checks.assertEqual(studio.succeed(f"{owner} devices").strip(), "")

    palette(desk, "Add a machine")
    keys(desk, "-k Tab -s 150 -d 10 'build@studio' -k Return")
    studio.wait_until_succeeds(f"{owner} devices | grep -Fx {desk_id}", timeout=timedelta(seconds=55))
    saved = f"{device_command} hosts list --json"

    def has_reported_name(_):
        hosts = json.loads(desk.succeed(saved))
        return [host["label"] for host in hosts if host["key"] == build_id] == ["studio"]

    retry(has_reported_name, timeout=timedelta(seconds=55))
    studio.succeed("systemctl stop sshd.service")
    selected = json.loads(desk.succeed(f"{device_command} --server studio api catalog"))
    by_key = json.loads(desk.succeed(f"{device_command} --server {build_id} api catalog"))
    checks.assertEqual(selected["host_name"], "studio")
    checks.assertEqual(selected["epoch"], by_key["epoch"])
    shell(desk, "id -un > /tmp/ssh-owner")
    studio.wait_until_succeeds("grep -Fx build /tmp/ssh-owner", timeout=timedelta(seconds=25))
    checks.assertEqual(studio.succeed(f"{owner} devices").strip(), desk_id)

with subtest("pair once, reject reuse by a second device, and revoke a live subscription"):
    forge.succeed("systemctl stop kade-peer-dev")
    identity = "KADE_IDENTITY_FILE=/home/dev/pair.key"
    admin = f"runuser -u dev -- env {identity} kade peer"
    publish = (
        f"--uid=dev --setenv=PATH=$PATH env {identity} kade peer serve "
        "--direct-only --port 49153 --session-dir /run/kade-workspace-dev"
    )
    forge.succeed(f"systemd-run --unit=invite {publish} --pair-qr")
    read = "journalctl -u invite -o cat | grep '^kadepair1[.]'"
    forge.wait_until_succeeds(read, timeout=timedelta(seconds=15))
    invite = forge.succeed(read).strip()
    for machine in clients.values():
        machine.succeed(f"umask 077; echo {quote(invite)} > /tmp/invite.ticket")
    invited_host = catalog(desk, "invite")["host_name"]
    checks.assertEqual(invited_host, "forge")
    denied = laptop.fail(
        f"{peer_command} api catalog < /tmp/invite.ticket 2>&1"
    )
    checks.assertIn("Pairing invitation", denied)
    paired = desk.succeed(f"runuser -u dev -- env {device} kade peer id").strip()
    if forge.succeed(f"{admin} devices").strip() != paired:
        raise AssertionError("Expected only the desk in Forge's list of paired devices")

    forge.succeed("systemctl stop invite", f"systemd-run --unit=paired {publish} --paired")
    read = "journalctl -u paired -o cat | grep '^kade1[.]'"
    forge.wait_until_succeeds(read, timeout=timedelta(seconds=15))
    ticket = forge.succeed(read).strip()
    desk.succeed(
        f"echo {quote(ticket)} > /tmp/paired.ticket",
        f"systemd-run --unit=watcher --uid=dev --setenv=PATH=$PATH env {device} "
        "/bin/sh -c 'exec kade peer api watch < /tmp/paired.ticket > /tmp/catalog'",
    )
    desk.wait_until_succeeds("grep -q forge /tmp/catalog", timeout=timedelta(seconds=10))

    forge.succeed(f"{admin} revoke {paired}")
    desk.wait_until_succeeds("systemctl is-failed watcher", timeout=timedelta(seconds=10))
    desk.succeed("journalctl -u watcher -o cat | grep 'device revoked'")
    denied = desk.fail(
        f"{peer_command} api catalog < /tmp/paired.ticket 2>&1"
    )
    checks.assertIn("device not allowed", denied)
    if forge.succeed(f"{admin} devices").strip():
        raise AssertionError("Forge still lists paired devices after revocation")
    forge.succeed(cli + "terminals | grep '^main'")
