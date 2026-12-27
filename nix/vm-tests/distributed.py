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
