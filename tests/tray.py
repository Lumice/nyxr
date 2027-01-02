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
ITEM = "org.kde.StatusNotifierItem"
MENU = "com.canonical.dbusmenu"


class Watcher(dbus.service.Object):
    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        assert interface == WATCHER and name == "IsStatusNotifierHostRegistered"
        return dbus.Boolean(True)

    @dbus.service.method(WATCHER, in_signature="s", out_signature="", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, path, sender):
        GLib.idle_add(self.show, sender, str(path))

    def show(self, sender, path):
        # The panel and watcher can be separate processes.
        panel = dbus.SessionBus(private=True)
        # Closing the fake panel must leave the watcher and test runner alive.
        panel.set_exit_on_disconnect(False)
        item = panel.get_object(sender, path, introspect=False)
        menu = panel.get_object(sender, "/Menu", introspect=False)

        def props():
            return item.GetAll(ITEM, dbus_interface=PROPERTIES, timeout=2)

        def labels():
            _, (_, _, children) = menu.GetLayout(
                0, -1, [], signature="iias", dbus_interface=MENU, timeout=2
            )
            return [child[1]["label"] for child in children]

        info = props()
        icon = info["IconPixmap"]
        assert icon
        if hasattr(self, "updated_icon"):
            assert icon == self.updated_icon
            assert info["ToolTip"][2] == "nyxr, in a call, muted, deafened, unread"
            assert labels() == ["Open nyxr", "Unmute", "Undeafen", "Quit"]
            # Disconnect without sending StatusNotifierHostUnregistered.
            GLib.timeout_add(200, panel.close)
            return

        assert info["ToolTip"][2] == "nyxr"
        assert labels() == ["Open nyxr", "Mute", "Deafen", "Quit"]

        def update():
            marked = props()
            assert marked["ToolTip"][2] == "nyxr, in a call, muted, deafened, unread"
            assert marked["IconPixmap"] != icon
            assert labels() == ["Open nyxr", "Unmute", "Undeafen", "Quit"]
            self.updated_icon = marked["IconPixmap"]
            signal.remove()
            bus.release_name(WATCHER)
            GLib.timeout_add(200, restart)

        def restart():
            panel.close()
            bus.request_name(WATCHER, dbus.bus.NAME_FLAG_DO_NOT_QUEUE)

        signal = panel.add_signal_receiver(
            update, signal_name="NewToolTip", dbus_interface=ITEM, bus_name=sender, path=path
        )
        menu.Event(2, "clicked", dbus.String("", variant_level=1), 0,
                   signature="isvu", dbus_interface=MENU, timeout=2)


if len(sys.argv) == 2:
    os.execlp("dbus-run-session", "dbus-run-session", "--", sys.executable, __file__, sys.argv[1], "--private")

if len(sys.argv) != 3 or sys.argv[2] != "--private":
    raise SystemExit("usage: tests/tray.py TEST_EXECUTABLE")

DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
bus.request_name(WATCHER, dbus.bus.NAME_FLAG_DO_NOT_QUEUE)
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
