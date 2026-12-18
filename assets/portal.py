# SPDX-License-Identifier: GPL-2.0-or-later
# pingpong screen on Linux: a picture of the screen through the desktop portal (no dialog); prints its path.
import os, sys
from gi.repository import Gio, GLib
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
token = "pingpong%d" % os.getpid()
sender = bus.get_unique_name()[1:].replace(".", "_")
path = "/org/freedesktop/portal/desktop/request/%s/%s" % (sender, token)
loop, result = GLib.MainLoop(), {}
def done(conn, sender_name, obj, iface, signal, params):
    code, res = params.unpack()
    result["code"], result["uri"] = code, res.get("uri", "")
    loop.quit()
bus.signal_subscribe("org.freedesktop.portal.Desktop", "org.freedesktop.portal.Request", "Response", path, None, Gio.DBusSignalFlags.NO_MATCH_RULE, done)
bus.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Screenshot", "Screenshot",
              GLib.Variant("(sa{sv})", ("", {"handle_token": GLib.Variant("s", token), "interactive": GLib.Variant("b", False)})),
              None, Gio.DBusCallFlags.NONE, 10000, None)
GLib.timeout_add_seconds(15, loop.quit)
loop.run()
if result.get("code") == 0 and result["uri"].startswith("file://"):
    print(GLib.filename_from_uri(result["uri"])[0])
else:
    sys.exit("no picture (the portal answered %s)" % result.get("code", "nothing"))
