# For the Linux CI only (.github/scripts/linux-guard-tests.sh): a window as a release build makes it, to show what a
# switch does to WebKitGTK and GTK themselves on this runner, without the app:
#   gtk-probe.py off       a WebKitGTK web view, developer extras off (a release build's)
#   gtk-probe.py plain     a GTK window with a label only: nothing in it takes keys before GTK's own bindings
# It quits after 30 s.
import sys

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk  # noqa: E402

window = Gtk.Window(title="probe")
if sys.argv[1:] == ["plain"]:
    window.add(Gtk.Label(label="probe"))
else:
    gi.require_version("WebKit2", "4.1")
    from gi.repository import WebKit2  # noqa: E402

    view = WebKit2.WebView()
    view.get_settings().set_enable_developer_extras(sys.argv[1:] == ["extras"])
    view.load_html("<h1>probe</h1>", "http://localhost/")
    window.add(view)
window.set_default_size(400, 300)
window.show_all()
GLib.timeout_add_seconds(30, Gtk.main_quit)
Gtk.main()
