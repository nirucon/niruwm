#!/usr/bin/env python3
"""A stand-in logind for tests/sleep-lock.sh, on a private bus.

Implements Manager.Inhibit (returns the write end of a pipe as the
inhibitor) and emits PrepareForSleep. Commands on stdin, one per line:
  sleep   emit PrepareForSleep(true), wait until every inhibitor taken so far
          is closed (or 10 s), print "released MS" (milliseconds), then emit
          PrepareForSleep(false)
  sleep-elogind MS
          the same, but like elogind: Inhibit for sleep is refused with
          OperationInProgress for MS milliseconds after PrepareForSleep(false)
  quit
Every Inhibit call is printed as "inhibit WHAT|WHO|WHY|MODE".
"""
import os
import sys
import time

from gi.repository import Gio, GLib

XML = """
<node>
  <interface name="org.freedesktop.login1.Manager">
    <method name="Inhibit">
      <arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="h" direction="out"/>
    </method>
    <signal name="PrepareForSleep"><arg type="b"/></signal>
  </interface>
</node>
"""
PATH = "/org/freedesktop/login1"
IFACE = "org.freedesktop.login1.Manager"
held = []  # read ends of inhibitor pipes still open on the client side
busy_until = 0.0  # Inhibit refused until then (elogind after a wake-up)


def say(text):
    print(text, flush=True)


def on_call(conn, sender, path, iface, method, params, invocation):
    if method != "Inhibit":
        invocation.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)
        return
    if time.monotonic() < busy_until:
        say("refused " + "|".join(params.unpack()))
        invocation.return_dbus_error("org.freedesktop.login1.OperationInProgress",
                                     "The operation inhibition has been requested for is already running")
        return
    say("inhibit " + "|".join(params.unpack()))
    r, w = os.pipe()
    fds = Gio.UnixFDList.new()
    fds.append(w)
    os.close(w)
    held.append(r)
    invocation.return_value_with_unix_fd_list(GLib.Variant("(h)", (0,)), fds)


def closed(fd):
    """True once every write end is closed (read returns EOF)."""
    import select
    ready, _, _ = select.select([fd], [], [], 0)
    return bool(ready) and os.read(fd, 1) == b""


bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
node = Gio.DBusNodeInfo.new_for_xml(XML)
bus.register_object(PATH, node.interfaces[0], on_call, None, None)
owned = bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
                      "org.freedesktop.DBus", "RequestName",
                      GLib.Variant("(su)", ("org.freedesktop.login1", 4)),
                      None, 0, -1, None)
say("ready")
loop = GLib.MainLoop()


def emit(value):
    bus.emit_signal(None, PATH, IFACE, "PrepareForSleep", GLib.Variant("(b)", (value,)))
    bus.flush_sync(None)


def wait_released():
    start = time.monotonic()
    pending = list(held)
    while pending and time.monotonic() - start < 10:
        ctx = GLib.MainContext.default()
        while ctx.pending():
            ctx.iteration(False)
        pending = [fd for fd in pending if not closed(fd)]
        time.sleep(0.01)
    for fd in held:
        try:
            os.close(fd)
        except OSError:
            pass
    held.clear()
    return None if pending else int((time.monotonic() - start) * 1000)


def on_stdin(channel, condition):
    line = channel.readline()
    if not line or line.strip() == "quit":
        loop.quit()
        return False
    words = line.split()
    if words and words[0] in ("sleep", "sleep-elogind"):
        global busy_until
        emit(True)
        ms = wait_released()
        say("released %s" % ("never" if ms is None else ms))
        if words[0] == "sleep-elogind":
            busy_until = time.monotonic() + int(words[1]) / 1000
        emit(False)
    return True


ch = GLib.IOChannel.unix_new(sys.stdin.fileno())
GLib.io_add_watch(ch, GLib.IO_IN | GLib.IO_HUP, on_stdin)
loop.run()
