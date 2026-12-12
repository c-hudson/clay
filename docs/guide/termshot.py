#!/usr/bin/env python3
"""A picture of Clay's terminal interface, for the guide.

    broadwayd :48 &
    GDK_BACKEND=broadway BROADWAY_DISPLAY=:48 \\
        termshot.py <out.png> <home dir> <cols> <rows> <typed text> -- <program> [args...]

Runs the program in a real VTE terminal (the engine of xfce4-terminal and GNOME Terminal)
on a headless broadway display, so no window opens on the desktop. After the program has
started, the typed text is sent as if typed (a `\\r` in it is Enter), and the terminal is
drawn to <out.png> at twice its size."""
import os
import sys

import cairo
import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
gi.require_version("Vte", "2.91")
from gi.repository import Gdk, GLib, Gtk, Pango, Vte  # noqa: E402

split = sys.argv.index("--")
out, home, cols, rows, typed = sys.argv[1:split]
argv = sys.argv[split + 1:]
cols, rows = int(cols), int(rows)
SCALE = 2

# Broadway has no DPI of its own: without this every size comes out wrong.
Gtk.Settings.get_default().props.gtk_xft_dpi = 96 * 1024


def rgba(spec):
    c = Gdk.RGBA()
    c.parse(spec)
    return c


term = Vte.Terminal()
term.set_font(Pango.FontDescription("DejaVu Sans Mono 11"))
# The Tango palette on a near-black background: what most Linux terminals show.
palette = ["#2e3436", "#cc0000", "#4e9a06", "#c4a000", "#3465a4", "#75507b", "#06989a", "#d3d7cf",
           "#555753", "#ef2929", "#8ae234", "#fce94f", "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec"]
term.set_colors(rgba("#e6e6e6"), rgba("#14161c"), [rgba(c) for c in palette])
term.set_cursor_blink_mode(Vte.CursorBlinkMode.OFF)
term.set_size(cols, rows)

window = Gtk.Window()
window.set_default_size(cols * term.get_char_width() + 2, rows * term.get_char_height() + 2)
window.add(term)
window.show_all()

env = [f"HOME={home}", "TERM=xterm-256color", "LANG=C.UTF-8", "LC_ALL=C.UTF-8",
       f"PATH={os.environ.get('PATH', '/usr/bin:/bin')}"]
term.spawn_async(Vte.PtyFlags.DEFAULT, home, argv, env, GLib.SpawnFlags.DEFAULT,
                 None, None, -1, None, None, None)


def type_it():
    term.feed_child(typed.encode().decode("unicode_escape").encode())
    return False


def snapshot():
    width, height = term.get_allocated_width(), term.get_allocated_height()
    surface = cairo.ImageSurface(cairo.FORMAT_RGB24, width * SCALE, height * SCALE)
    cr = cairo.Context(surface)
    cr.scale(SCALE, SCALE)
    term.draw(cr)
    surface.write_to_png(out)
    print(f"termshot: {out} ({width * SCALE}x{height * SCALE})")
    Gtk.main_quit()
    return False


GLib.timeout_add(3500, type_it)
GLib.timeout_add(6000, snapshot)
Gtk.main()
