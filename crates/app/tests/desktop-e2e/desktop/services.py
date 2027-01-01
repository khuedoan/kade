"""Private XDG services for the desktop tests. Do not use the user's session bus."""

import json
import sys
from pathlib import Path

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

NOTICES = "org.freedesktop.Notifications"
SETTINGS = "org.freedesktop.portal.Settings"
CHOOSER = "org.freedesktop.portal.FileChooser"
CONTROL = "dev.kade.Test"
root = Path(sys.argv[1])


class Notifications(dbus.service.Object):
    count = 0

    @dbus.service.method(NOTICES, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replaces, icon, title, body, actions, hints, timeout):
        self.count += 1
        notice = {
            "title": title,
            "body": body,
            "actions": actions,
            "sound": hints.get("sound-name"),
            "silent": bool(hints.get("suppress-sound")),
        }
        with (root / "notices").open("a") as output:
            print(json.dumps(notice), file=output)
        return self.count

    @dbus.service.signal(NOTICES, signature="us")
    def ActionInvoked(self, number, action):
        pass

    @dbus.service.method(CONTROL)
    def Activate(self):
        self.ActionInvoked(self.count, "default")


class FileRequest(dbus.service.Object):
    @dbus.service.signal("org.freedesktop.portal.Request", signature="ua{sv}")
    def Response(self, status, results):
        pass

    def complete(self, path):
        if path:
            self.Response(0, {"uris": dbus.Array([Path(path).as_uri()], signature="s")})
        else:
            self.Response(1, {})
        self.remove_from_connection()
        return False


class Portal(dbus.service.Object):
    scheme = 1

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, interface, key):
        if interface == CHOOSER and key == "version":
            return dbus.UInt32(3)
        raise dbus.exceptions.DBusException("Missing property", name="org.freedesktop.DBus.Error.UnknownProperty")

    def choose(self, sender, kind, options):
        client = sender.lstrip(":").replace(".", "_")
        handle = f"/org/freedesktop/portal/desktop/request/{client}/{options['handle_token']}"
        request = FileRequest(bus, handle)
        selected = (root / "selection").read_text()
        with (root / "chooser").open("a") as log:
            print(kind, options.get("current_name", ""), file=log)
        GLib.idle_add(request.complete, selected)
        return handle

    @dbus.service.method(CHOOSER, in_signature="ssa{sv}", out_signature="o", sender_keyword="sender")
    def OpenFile(self, parent, title, options, sender=None):
        return self.choose(sender, "folder" if options.get("directory") else "file", options)

    @dbus.service.method(CHOOSER, in_signature="ssa{sv}", out_signature="o", sender_keyword="sender")
    def SaveFile(self, parent, title, options, sender=None):
        return self.choose(sender, "save", options)

    @dbus.service.method(SETTINGS, in_signature="ss", out_signature="v")
    def Read(self, namespace, key):
        if (namespace, key) != ("org.freedesktop.appearance", "color-scheme"):
            raise dbus.exceptions.DBusException("Missing setting", name="org.freedesktop.portal.Error.NotFound")
        return dbus.UInt32(self.scheme, variant_level=2)

    @dbus.service.signal(SETTINGS, signature="ssv")
    def SettingChanged(self, namespace, key, value):
        pass

    @dbus.service.method(CONTROL, in_signature="u")
    def SetAppearance(self, scheme):
        self.scheme = scheme
        self.SettingChanged("org.freedesktop.appearance", "color-scheme", dbus.UInt32(scheme))


DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
notices = Notifications(dbus.service.BusName(NOTICES, bus), "/org/freedesktop/Notifications")
portal = Portal(dbus.service.BusName("org.freedesktop.portal.Desktop", bus), "/org/freedesktop/portal/desktop")
(root / "ready").touch()
GLib.MainLoop().run()
