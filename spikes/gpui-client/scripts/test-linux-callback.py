"""Test the desktop entry and forwarding process on a private bus."""
import os
from pathlib import Path
import tempfile
import subprocess
import sys

from gi.repository import Gio, GLib

if len(sys.argv) == 2:
    with tempfile.TemporaryDirectory() as root:
        env = dict(os.environ, HOME=root, XDG_DATA_HOME=root + "/data",
                   XDG_CONFIG_HOME=root + "/config", XDG_CURRENT_DESKTOP="generic")
        Path(env["XDG_CONFIG_HOME"]).mkdir()
        env.pop("KDE_FULL_SESSION", None)
        env.pop("KDE_SESSION_VERSION", None)
        subprocess.run(["dbus-run-session", "--", sys.executable, __file__,
                        sys.argv[1], "--private"], env=env, check=True, timeout=20)
    sys.exit(0)

if len(sys.argv) != 3 or sys.argv[2] != "--private":
    sys.exit("pass the client executable as the only argument")


name = "com.github.shinaoka.koushi-gpui"
path = "/com/github/shinaoka/koushi_gpui"
uri = name + ":/auth/callback"
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
loop = GLib.MainLoop()
received = []


def opened(connection, sender, object_path, interface, method, args, invocation):
    received.append(args.unpack()[0])
    invocation.return_value(None)
    loop.quit()


api = Gio.DBusNodeInfo.new_for_xml("""
<node><interface name="org.freedesktop.Application">
<method name="Open"><arg type="as" direction="in"/>
<arg type="a{sv}" direction="in"/></method>
</interface></node>""")
bus.register_object(path, api.interfaces[0], opened)
result = bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
                       "org.freedesktop.DBus", "RequestName",
                       GLib.Variant("(su)", (name, 4)), None, 0, 3000)
assert result.unpack() == (1,)
installer = Path(__file__).with_name("install-linux-callback.sh")
subprocess.run([installer, sys.argv[1]], check=True)
for command in ([sys.argv[1], "--open-url", uri], ["gio", "open", uri]):
    received.clear()
    client = subprocess.Popen(command)
    timer = GLib.timeout_add_seconds(5, loop.quit)
    loop.run()
    assert client.wait(timeout=5) == 0
    assert received == [[uri]]
    GLib.source_remove(timer)
