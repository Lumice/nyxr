"""Run the Camera and Background portal test on an isolated bus."""
import os
import subprocess
import sys

import dbus
import dbus.lowlevel
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

DESKTOP = "org.freedesktop.portal.Desktop"
CAMERA = "org.freedesktop.portal.Camera"
BACKGROUND = "org.freedesktop.portal.Background"
REQUEST = "org.freedesktop.portal.Request"


class Portal(dbus.service.Object):
    presence = 0
    camera = 0
    background = 0

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        assert interface == CAMERA and name == "IsCameraPresent"
        assert self.camera == 0
        self.presence += 1
        return dbus.Boolean(self.presence > 1, variant_level=1)

    def answer(self, sender, token, code, result):
        path = "/org/freedesktop/portal/desktop/request/" + sender[1:].replace(".", "_") + "/" + token
        if code is not None:
            # The real portal directs Response to the caller. Send it early
            # to exercise the client even when it arrives before the reply.
            signal = dbus.lowlevel.SignalMessage(path, REQUEST, "Response")
            signal.set_destination(sender)
            signal.append(code, result, signature="ua{sv}")
            bus.send_message(signal)
        return path

    @dbus.service.method(CAMERA, in_signature="a{sv}", out_signature="o", sender_keyword="sender")
    def AccessCamera(self, options, sender):
        assert self.presence == 2
        self.camera += 1
        return self.answer(sender, options["handle_token"], [1, 0, None][self.camera - 1], {})

    @dbus.service.method(CAMERA, in_signature="a{sv}", out_signature="h")
    def OpenPipeWireRemote(self, options):
        assert self.camera == 2 and not options
        read, write = os.pipe()
        try:
            os.write(write, b"camera")
            return dbus.types.UnixFd(read)
        finally:
            os.close(write)
            os.close(read)

    @dbus.service.method(BACKGROUND, in_signature="sa{sv}", out_signature="o", sender_keyword="sender")
    def RequestBackground(self, window, options, sender):
        assert not window
        assert list(options["commandline"]) == ["nyxr", "--login"]
        code, requested, startup, allowed = [
            (0, True, True, True),
            (1, True, False, False),
            (0, False, False, True),
            (None, True, False, False),
        ][self.background]
        assert bool(options["autostart"]) == requested
        assert options["reason"]
        self.background += 1
        values = {"autostart": dbus.Boolean(startup), "background": dbus.Boolean(allowed)}
        return self.answer(sender, options["handle_token"], code, values)


if len(sys.argv) == 2:
    os.execlp("dbus-run-session", "dbus-run-session", "--", sys.executable, __file__, sys.argv[1], "--private")

if len(sys.argv) != 3 or sys.argv[2] != "--private":
    raise SystemExit("usage: tests/portals.py TEST_EXECUTABLE")

DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName(DESKTOP, bus, do_not_queue=True)
portal = Portal(bus, "/org/freedesktop/portal/desktop")
loop = GLib.MainLoop()
with subprocess.Popen(
    [sys.argv[1], "--ignored", "flatpak_portal_answers"],
    env=dict(os.environ, NYXR_TEST_PORTALS="1"),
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
        raise SystemExit("portal test timed out")
    sys.exit(test.returncode)
