#!/bin/sh
# A locked screen goes dark even while a program asks the screensaver to wait.
#
# Usage: sh tests/idle-app-lock.sh BINDIR
#   BINDIR  release build directory (niruidle)
#
# Runs NIRUIDLE on a private Xvfb server and a private session bus with a
# six-second minute (NIRUIDLE_TEST_MINUTE): screensaver after 1 minute, lock
# 1 later, display off 1 after the lock. A stand-in program holds an
# org.freedesktop.ScreenSaver Inhibit the whole time, like a Helium "Video
# Wake Lock". Checks:
#   - unlocked, the request holds the screensaver and the lock back;
#   - a lock by hand (another program's lock window) goes dark 1 minute
#     later despite the request, and the log says why;
#   - a new request while locked and dark does not light the display;
#   - input lights it; after the unlock the request holds the ladder again;
#   - a session inhibition (studio, presenting) still holds a locked display.
#
# Needs: Xvfb, xdotool, xprop, xwininfo, dbus-daemon, python3 with GObject
# introspection (Gio). Takes about a minute. Never touches DISPLAY :0 or the
# real HOME.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu

BINDIR=$(CDPATH='' cd -- "${1:?usage: idle-app-lock.sh BINDIR}" && pwd)
DISP=${IDLE_TEST_DISPLAY:-:93}
NUM=${DISP#:}
MINUTE=6

T=$(mktemp -d "${TMPDIR:-/tmp}/niruidle-applock.XXXXXX")
H="$T/home"
mkdir -p "$H/.config/niruwm" "$T/bin" "$T/run"
chmod 700 "$T/run"
EVENTS="$T/events"
: > "$EVENTS"

XVFB=""
BUS_PID=""
IDLE=""
HOLDERS=""
fail() {
  echo "FAIL $*"
  echo "--- niruidle log ---"; cat "$T/idle.log" 2>/dev/null || :
  echo "--- events ---"; cat "$EVENTS" 2>/dev/null || :
  exit 1
}
ok() { echo "OK   $*"; }
cleanup() {
  for p in $HOLDERS $IDLE; do kill "$p" 2>/dev/null || :; done
  sleep 0.3
  pkill -f "$T" 2>/dev/null || :
  [ -z "$XVFB" ] || kill "$XVFB" 2>/dev/null || :
  [ -z "$BUS_PID" ] || kill "$BUS_PID" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM

cat > "$T/bin/niruscreensaver" <<EOF
#!/bin/sh
echo "saver \$(date +%s)" >> "$EVENTS"
exec sleep 100000
EOF
cat > "$T/bin/nirulock" <<EOF
#!/bin/sh
echo "lock \$(date +%s)" >> "$EVENTS"
exec sleep 100000
EOF
cp "$BINDIR/niruidle" "$T/bin/"
chmod 755 "$T/bin"/*

cat > "$H/.config/niruwm/config.toml" <<EOF
[idle]
screensaver_timeout = 1
lock_after_screensaver = 1
dpms_off_after_lock = 1
honor_app_inhibit = true
EOF

Xvfb "$DISP" -screen 0 800x600x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
XVFB=$!
i=0
while [ ! -S "/tmp/.X11-unix/X$NUM" ]; do
  i=$((i + 1)); [ "$i" -gt 100 ] && fail "Xvfb did not start"
  sleep 0.1
done
x() { env DISPLAY="$DISP" "$@"; }
ROOT=$(x xwininfo -root 2>/dev/null | awk '/Window id:/ { print $4; exit }')
[ -n "$ROOT" ] || fail "cannot find the root window"

: > "$T/bus.info"
env -i HOME="$H" PATH=/usr/bin:/bin dbus-daemon --session --nofork --print-address=1 --print-pid=1 > "$T/bus.info" 2>/dev/null &
i=0
until [ "$(wc -l < "$T/bus.info")" -ge 2 ]; do
  i=$((i + 1)); [ "$i" -le 200 ] || fail "cannot start a private session bus"
  sleep 0.025
done
BUS=$(sed -n 1p "$T/bus.info")
BUS_PID=$(sed -n 2p "$T/bus.info")

spawn() {
  (exec env -i HOME="$H" DISPLAY="$DISP" PATH="$T/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" \
    LANG=C.UTF-8 DBUS_SESSION_BUS_ADDRESS="$BUS" NIRUIDLE_TEST_MINUTE=$MINUTE "$@") &
}
START=$(date +%s)
wait_log() { # PATTERN LIMIT (seconds from now)
  wl_end=$(($(date +%s) + $2))
  until grep -qF -- "$1" "$T/idle.log"; do
    [ "$(date +%s)" -le "$wl_end" ] || fail "no '$1' in the niruidle log within $2 s"
    sleep 0.2
  done
}
# Xvfb has no DPMS, so the display state comes from the log: the last
# "display off" or "display on" line.
monitor() {
  grep -E "display (off|on)$" "$T/idle.log" | tail -n 1 | grep -q "display off$" && echo Off || echo On
}
lock_by_hand() { x xprop -root -f _NIRU_LOCK_READY 32c -set _NIRU_LOCK_READY "$(printf '%d' "$ROOT")"; }
cat > "$T/holder.py" <<'EOF'
import os
from gi.repository import Gio, GLib
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
import sys
bus.call_sync("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver",
              "org.freedesktop.ScreenSaver", "Inhibit",
              GLib.Variant("(ss)", (sys.argv[1], "Video Wake Lock")),
              GLib.VariantType("(u)"), Gio.DBusCallFlags.NONE, 5000, None)
print("pid", os.getpid(), flush=True)
GLib.MainLoop().run()
EOF
HOLDN=0
hold() { # APP
  HOLDN=$((HOLDN + 1))
  out="$T/holder.$HOLDN"
  spawn python3 "$T/holder.py" "$1" > "$out" 2>&1
  i=0
  until pid=$(sed -n 's/^pid //p' "$out") && [ -n "$pid" ]; do
    i=$((i + 1)); [ "$i" -gt 100 ] && fail "the holder did not start: $(cat "$out")"
    sleep 0.1
  done
  HOLDERS="$HOLDERS $pid"
}

x xdotool mousemove 10 10
spawn "$T/bin/niruidle" >>"$T/idle.log" 2>&1
IDLE=$!
wait_log "owns org.freedesktop.ScreenSaver" 10

# Unlocked: the request holds the ladder past the screensaver and the lock.
hold Helium
wait_log "app inhibit on: Helium (Video Wake Lock)" 10
wait_log "idle inhibition on (1 program request)" 10
sleep 15
[ -z "$(cat "$EVENTS")" ] || fail "the ladder ran while unlocked with a request held"
ok "unlocked: a request holds the screensaver and the lock back"

# Locked by hand: dark one minute (6 s) later, request or not.
lock_by_hand
t0=$(date +%s)
wait_log "locked: program requests do not keep the display on" 10
wait_log "s: display off" 15
dt=$(($(date +%s) - t0))
[ "$dt" -ge 5 ] || fail "dark $dt s after the lock, before the 6 s delay"
[ "$(monitor)" = Off ] || fail "the display is $(monitor) after display off"
ok "locked with a request held: display off after $dt s"

# A new request while locked and dark does not light it up.
hold mpv
wait_log "app inhibit on: mpv (Video Wake Lock)" 10
sleep 7
[ "$(monitor)" = Off ] || fail "a request while locked lit the display"
ok "a request while locked and dark leaves it dark"

# A session inhibition (studio, presenting) lights the lock and holds it.
x xprop -root -f _NIRU_IDLE_INHIBIT 8s -set _NIRU_IDLE_INHIBIT studio
wait_log "idle inhibition on (session)" 10
sleep 1
[ "$(monitor)" = On ] || fail "a session inhibition left the lock dark"
c=$(grep -c "s: display off" "$T/idle.log")
sleep 10
[ "$(grep -c "s: display off" "$T/idle.log")" -eq "$c" ] || fail "dark during a session inhibition"
x xprop -root -remove _NIRU_IDLE_INHIBIT
ok "a session inhibition still holds a locked display on"

# Unlock (input, then the lock window goes): the requests hold again.
x xdotool mousemove 50 50
x xprop -root -remove _NIRU_LOCK_READY
wait_log "external lock cleared" 10
: > "$EVENTS"
sleep 15
[ -z "$(cat "$EVENTS")" ] || fail "after the unlock the ladder ran despite the requests"
[ "$(monitor)" = On ] || fail "the display is $(monitor) after the unlock"
ok "after the unlock the requests hold the ladder again"

echo "PASS a locked screen goes dark despite program requests ($(($(date +%s) - START)) s)"
