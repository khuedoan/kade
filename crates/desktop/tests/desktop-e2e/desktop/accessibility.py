"""Read and operate the private desktop through the AT-SPI bus."""

import json
import sys
import time

import dbus

properties = "org.freedesktop.DBus.Properties"
accessible = "org.a11y.atspi.Accessible"
value_interface = "org.a11y.atspi.Value"
range_keys = ("MinimumValue", "CurrentValue", "MaximumValue", "MinimumIncrement")

launcher = dbus.SessionBus().get_object("org.a11y.Bus", "/org/a11y/bus")
if len(sys.argv) == 1:
    launcher.Set("org.a11y.Status", "IsEnabled", True, dbus_interface=properties)
bus = dbus.bus.BusConnection(launcher.GetAddress(dbus_interface="org.a11y.Bus"))
root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")


def tree():
    pending = [root]
    while pending:
        name, path = pending.pop()
        node = bus.get_object(name, path, introspect=False)
        yield str(node.Get(accessible, "Name", dbus_interface=properties)), node
        pending.extend(node.GetChildren(dbus_interface=accessible))


def center(node):
    x, y, width, height = node.GetExtents(
        dbus.UInt32(1), dbus_interface="org.a11y.atspi.Component"
    )
    return x + width // 2, y + height // 2


def matching_node(label, node, args, seen):
    match args:
        case ["description", expected]:
            actual = str(node.Get(accessible, "Description", dbus_interface=properties))
        case ["range", *values] if len(values) == len(range_keys):
            bounds = node.GetAll(value_interface, dbus_interface=properties)
            actual = [float(bounds[key]) for key in range_keys]
            expected = list(map(float, values))
        case ["value", expected]:
            actual = float(node.Get(value_interface, "CurrentValue", dbus_interface=properties))
            expected = float(expected)
        case ["selected"]:
            # AT-SPI StateType.SELECTED is bit 23 in the first state word.
            state = node.GetState(dbus_interface=accessible)
            return node if state[0] & (1 << 23) else None
        case ["center", name] if name != label:
            _, row = center(node)
            for other, control in tree():
                if other == name and abs(center(control)[1] - row) <= 1:
                    return control
            return None
        case [] | ["leftmost"] | ["center", _] | ["press"] | ["without", *_] | ["set", _]:
            return node
        case _:
            sys.exit(f"Unexpected arguments {args!r}")

    seen.append(actual)
    return node if actual == expected else None


def find(expected, args):
    excluded = set(args[1:]) if args[:1] == ["without"] else set()
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        seen = []
        try:
            found = None
            for label, node in tree():
                seen.append(label)
                if label in excluded:
                    break
                if label == expected:
                    found = matching_node(label, node, args, seen)
                    if found is not None and not excluded:
                        return found
            else:
                if found is not None:
                    return found
        except dbus.DBusException as exc:
            seen.append(str(exc))
        time.sleep(0.05)
    sys.exit(f"Missing {expected!r} {args!r} in {seen!r}")


if len(sys.argv) > 1:
    args = sys.argv[2:]
    node = find(sys.argv[1], args)
    match args:
        case ["press"]:
            if not node.DoAction(0, dbus_interface="org.a11y.atspi.Action"):
                sys.exit(f"Could not press {sys.argv[1]!r}")
        case ["leftmost"]:
            print(json.dumps(min(center(n) for label, n in tree() if label == sys.argv[1])))
        case ["center", _]:
            print(json.dumps(center(node)))
        case ["set", value]:
            limit = {"minimum": "MinimumValue", "maximum": "MaximumValue"}.get(value)
            if limit:
                value = node.Get(value_interface, limit, dbus_interface=properties)
            node.Set(
                value_interface,
                "CurrentValue",
                dbus.Double(value, variant_level=1),
                dbus_interface=properties,
            )
            if limit:
                find(sys.argv[1], ["value", value])
