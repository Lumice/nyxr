"""Run the native tray test with a simulated panel on an isolated bus."""
import os
import subprocess
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

WATCHER = "org.kde.StatusNotifierWatcher"
PROPERTIES = "org.freedesktop.DBus.Properties"


class Watcher(dbus.service.Object):
    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        assert interface == WATCHER and name == "IsStatusNotifierHostRegistered"
        return dbus.Boolean(True)

    @dbus.service.method(WATCHER, in_signature="s", out_signature="", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, path, sender):
        GLib.idle_add(self.show, sender, str(path))

    def show(self, sender, path):
        # The panel and watcher can be separate processes. Disconnect only
        # the panel, without sending StatusNotifierHostUnregistered.
        panel = dbus.SessionBus(private=True)
        item = panel.get_object(sender, path, introspect=False)
        props = item.GetAll("org.kde.StatusNotifierItem", dbus_interface=PROPERTIES, timeout=2)
        assert props["IconPixmap"]
        GLib.timeout_add(200, panel.close)


if len(sys.argv) == 2:
    os.execlp("dbus-run-session", "dbus-run-session", "--", sys.executable, __file__, sys.argv[1], "--private")

if len(sys.argv) != 3 or sys.argv[2] != "--private":
    raise SystemExit("usage: tests/tray.py TEST_EXECUTABLE")

DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName(WATCHER, bus, do_not_queue=True)
watcher = Watcher(bus, "/StatusNotifierWatcher")
loop = GLib.MainLoop()
with subprocess.Popen(
    [sys.argv[1], "--ignored", "losing_the_panel_restores_the_window"],
    env=dict(os.environ, NYXR_TEST_TRAY="1"),
) as test:
    def done():
        if test.poll() is None:
            return True
        loop.quit()
        return False

    GLib.timeout_add(50, done)
    GLib.timeout_add_seconds(12, loop.quit)
    loop.run()
    if test.poll() is None:
        test.kill()
        raise SystemExit("tray test timed out")
    sys.exit(test.returncode)
