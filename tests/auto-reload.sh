#!/bin/sh
# The desktop reloads by itself after a NIRUX update (NIRUWM 0.52):
# `nirux update` run without the session's display leaves
# ~/.local/share/nirux/reload-pending, and the session restarts NIRUWM in
# place at a safe moment (src/auto_reload.rs).
#
# Usage: sh tests/auto-reload.sh BINDIR NIRUBAR
#   BINDIR   release build directory (niruwm, niructl, niruidle, niruclipboard)
#   NIRUBAR  a nirubar binary for the bar
#
# Two NIRUX-style generations (A and B) under a throwaway HOME, as in
# tests/restart-in-place.sh. A fake lock (NIRULOCK's readiness property and
# its _NIRUWM_LOCK messages) stands in for the lock screen. Checked:
#   1. after the unlock, a waiting reload runs NIRUWM of the new generation,
#      every window keeps its workspace, map state and geometry, the focus
#      and the layouts stay, the notice says "NIRUX updated to X: desktop
#      reloaded", the marker is gone;
#   2. it never runs twice (the next unlock restarts nothing);
#   3. a marker older than the running manager is stale: removed, no restart;
#   4. a busy desktop (meeting mode, a fullscreen window) waits, and the
#      next unlock after it ends reloads;
#   5. auto_reload = "idle": the reload comes after the idle minutes without
#      any unlock (NIRUWM_RELOAD_IDLE_TEST shortens a minute to a second);
#   6. auto_reload = "off": nothing, and `niructl auto-reload status` says so;
#   7. the first update to 0.52: an older NIRUWM (OLD_NIRUWM=PATH) runs
#      `niructl tip --auto` after each unlock, and the new niructl applies
#      the waiting reload there; under a newer one tip --auto leaves it.
#
# Needs: Xvfb, xdotool, xprop, xwininfo, xterm, dbus-daemon, python3.
# Never touches DISPLAY :0 or the real HOME.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu

BINDIR=$(CDPATH='' cd -- "${1:?usage: auto-reload.sh BINDIR NIRUBAR}" && pwd)
NIRUBAR=${2:?usage: auto-reload.sh BINDIR NIRUBAR}
OLD_NIRUWM=${OLD_NIRUWM:-}
SRC=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
DISP=${AUTO_RELOAD_TEST_DISPLAY:-:94}
NUM=${DISP#:}

T=$(mktemp -d "${TMPDIR:-/tmp}/niruwm-autoreload.XXXXXX")
H="$T/home"
G="$H/.local/share/nirux"
# A stand-in /proc for the programs that block a reload (REAPER, NIRUCLIP,
# OBS): the real one may show the developer's own REAPER.
mkdir -p "$H/.local/bin" "$G/generations" "$H/.config/niruwm" "$H/.config/nirux" "$T/run" "$T/proc"
chmod 700 "$T/run"
MARKER=$G/reload-pending

fail() {
  echo "FAIL $*"
  [ ! -f "$T/before" ] || { echo "--- before ---"; cat "$T/before"; }
  [ ! -f "$T/after" ] || { echo "--- after ---"; cat "$T/after"; }
  echo "--- notices ---"; cat "$T/notices" 2>/dev/null || :
  echo "--- session.log (tail) ---"; tail -n 40 "$H/.local/state/niruwm/session.log" 2>/dev/null || :
  exit 1
}
ok() { echo "OK   $*"; }

for g in A B; do
  d="$G/generations/$g/bin"
  mkdir -p "$d"
  for b in niruwm niructl niruidle niruclipboard; do cp "$BINDIR/$b" "$d/$b"; done
  cp "$NIRUBAR" "$d/nirubar"
  cp "$SRC/session/niruwm-session" "$d/"
  chmod 755 "$d"/*
  printf 'suite 0.0.%s\n' "$([ "$g" = A ] && echo 1 || echo 2)" > "$G/generations/$g/manifest"
done
for b in niruwm niructl niruidle; do printf 'B' >> "$G/generations/B/bin/$b"; done
ln -s generations/A "$G/current"
for b in niruwm niructl niruidle nirubar niruwm-session niruclipboard; do
  ln -s "$G/current/bin/$b" "$H/.local/bin/$b"
done
printf '#!/bin/sh\nexit 0\n' > "$H/.local/bin/gammastep"
# NIRUWM starts its hooks only with a nirux in PATH; this one records.
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s/nirux.calls"\n' "$T" > "$H/.local/bin/nirux"
# The notices: one line per notify-send, its last two arguments.
cat > "$H/.local/bin/notify-send" <<EOF
#!/bin/sh
for a; do s=\$b; b=\$a; done
printf '%s | %s\n' "\$s" "\$b" >> "$T/notices"
EOF
chmod 755 "$H/.local/bin/gammastep" "$H/.local/bin/nirux" "$H/.local/bin/notify-send"
switch_to() {
  ln -sfn "generations/$1" "$G/current.new"
  mv -T "$G/current.new" "$G/current"
}
mark() { # VERSION [WRITTEN]
  printf 'version %s\nwritten %s\n' "$1" "${2:-$(date +%s)}" > "$MARKER.new"
  mv "$MARKER.new" "$MARKER"
}
settings() { { echo '[update]'; printf '%s\n' "$@"; } > "$H/.config/nirux/update.toml"; }

cat > "$H/.config/niruwm/session.conf" <<'EOF'
START_PICOM=0
START_SLEEP_LOCK=0
START_GESTURES=0
START_SESSIOND=0
WELCOME_NOTIFICATION=off
NOTIFICATION_PROVIDER=external
EOF
cat > "$H/.config/niruwm/config.toml" <<'EOF'
terminal = ["xterm"]
restore_session = false
EOF

Xvfb "$DISP" -screen 0 1600x900x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
XVFB=$!
SESSION=""
BUS_PID=""
cleanup() {
  [ -z "$SESSION" ] || kill "$SESSION" 2>/dev/null || :
  sleep 0.5
  kill "$XVFB" 2>/dev/null || :
  [ -z "$BUS_PID" ] || kill "$BUS_PID" 2>/dev/null || :
  pkill -f "$T" 2>/dev/null || :
  sleep 0.3
  rm -rf "$T" 2>/dev/null || { sleep 1; rm -rf "$T"; }
}
trap cleanup EXIT INT TERM
i=0
while [ ! -S "/tmp/.X11-unix/X$NUM" ]; do
  i=$((i + 1)); [ "$i" -gt 100 ] && fail "Xvfb did not start"
  sleep 0.1
done
: > "$T/bus.info"
env -i HOME="$H" PATH=/usr/bin:/bin dbus-daemon --session --nofork --print-address=1 --print-pid=1 > "$T/bus.info" 2>/dev/null &
i=0
until [ "$(wc -l < "$T/bus.info")" -ge 2 ]; do
  i=$((i + 1)); [ "$i" -le 200 ] || fail "no private D-Bus"
  sleep 0.025
done
BUS=$(sed -n 1p "$T/bus.info")
BUS_PID=$(sed -n 2p "$T/bus.info")
run() {
  env -i HOME="$H" DISPLAY="$DISP" PATH="$H/.local/bin:/usr/bin:/bin" \
    XDG_RUNTIME_DIR="$T/run" LANG=C.UTF-8 DBUS_SESSION_BUS_ADDRESS="$BUS" \
    NIRUWM_RELOAD_IDLE_TEST=1 NIRUX_RELOAD_PROC="$T/proc" "$@"
}
ctl() { run "$H/.local/bin/niructl" "$@"; }
prop() { run xprop -root "$1" 2>/dev/null | sed 's/^[^=]*= *//'; }

run "$H/.local/bin/niruwm-session" >"$T/session.out" 2>&1 &
SESSION=$!
i=0
until prop _NET_SUPPORTING_WM_CHECK | grep -q 0x; do
  i=$((i + 1)); [ "$i" -gt 100 ] && fail "NIRUWM did not start"
  kill -0 "$SESSION" 2>/dev/null || fail "session exited"
  sleep 0.1
done
sleep 1
ok "session started"

mine() {
  for pid in $(pgrep -u "$(id -u)" "$@" 2>/dev/null); do
    tr '\0' '\n' < "/proc/$pid/environ" 2>/dev/null | grep -qxF "HOME=$H" && echo "$pid"
  done
  return 0
}
open_term() {
  run xterm -class "$1" -title "$1" -e sh -c 'sleep 100000' >/dev/null 2>&1 &
  i=0
  until run xdotool search --class "^$1\$" >/dev/null 2>&1; do
    i=$((i + 1)); [ "$i" -gt 50 ] && fail "$1 did not map"
    sleep 0.1
  done
  sleep 0.3
}
win() { run xdotool search --class "^$1\$" | head -n 1; }
run xdotool mousemove 400 400
ctl tag 1; open_term W1a; open_term W1b; open_term W1c
ctl tag 2; open_term W2a; open_term W2b
ctl layout monocle
ctl tag 3; open_term W3a
ctl tag 1
run xdotool windowactivate "$(win W1b)" 2>/dev/null || :
sleep 0.5
snapshot() {
  for class in W1a W1b W1c W2a W2b W3a; do
    id=$(win "$class")
    desk=$(run xprop -id "$id" _NET_WM_DESKTOP 2>/dev/null | sed 's/.*= //')
    info=$(run xwininfo -id "$id" 2>/dev/null)
    state=$(printf '%s\n' "$info" | awk -F: '/Map State/{gsub(/ /,"",$2); print $2}')
    geo=$(printf '%s\n' "$info" | awk '/-geometry/{print $2}')
    [ "$state" = IsViewable ] || geo=hidden
    echo "$class desk=$desk $state $geo"
  done
  echo "order $(prop _NET_CLIENT_LIST | tr -d ' ')"
  echo "active $(prop _NET_ACTIVE_WINDOW)"
  echo "desktop $(prop _NET_CURRENT_DESKTOP)"
  echo "layout $(prop _NIRUWM_LAYOUT)"
  echo "monitors $(prop _NIRUWM_MONITORS)"
}
BEFORE=$(snapshot)
printf '%s\n' "$BEFORE" > "$T/before"

# NIRULOCK's contract: _NIRU_LOCK_READY names its mapped window, and a
# _NIRUWM_LOCK message to the manager's check window says locked (1) or
# unlocked (0). A test window stands in for the lock window.
cat > "$T/lock.py" <<'PY'
import ctypes, sys
x = ctypes.CDLL("libX11.so.6")
x.XOpenDisplay.restype = ctypes.c_void_p
x.XInternAtom.restype = ctypes.c_ulong
x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
x.XDefaultRootWindow.restype = ctypes.c_ulong
x.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
x.XChangeProperty.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong,
                              ctypes.c_int, ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
x.XDeleteProperty.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong]
x.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
x.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x.XCloseDisplay.argtypes = [ctypes.c_void_p]
class ClientMessage(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
                ("display", ctypes.c_void_p), ("window", ctypes.c_ulong),
                ("message_type", ctypes.c_ulong), ("format", ctypes.c_int),
                ("data", ctypes.c_long * 5), ("pad", ctypes.c_long * 12)]
state, lockwin, check = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
d = x.XOpenDisplay(None)
root = x.XDefaultRootWindow(d)
ready = x.XInternAtom(d, b"_NIRU_LOCK_READY", 0)
if state:
    value = (ctypes.c_long * 1)(lockwin)
    x.XChangeProperty(d, root, ready, 33, 32, 0, value, 1)
else:
    x.XDeleteProperty(d, root, ready)
ev = ClientMessage()
ev.type = 33
ev.window = check
ev.message_type = x.XInternAtom(d, b"_NIRUWM_LOCK", 0)
ev.format = 32
ev.data[0] = state
x.XSendEvent(d, check, 0, 0, ctypes.byref(ev))
x.XSync(d, 0)
x.XCloseDisplay(d)
PY
lock() { # 1|0
  check=$(prop _NET_SUPPORTING_WM_CHECK | sed 's/.*# //' | awk '{print $1}')
  run python3 -I "$T/lock.py" "$1" "$(printf '%d' "$(win W3a)")" "$(printf '%d' "$check")" ||
    fail "could not fake the lock ($1)"
}
cycle() { lock 1; sleep 0.5; lock 0; }
wm() { mine -x niruwm; }
wait_restart() { # OLD-PID SECONDS
  i=0
  while [ "$(wm)" = "$1" ] || [ -z "$(wm)" ]; do
    i=$((i + 1)); [ "$i" -gt $(($2 * 10)) ] && return 1
    sleep 0.1
  done
  # The new manager adopts the windows and the notice follows.
  sleep 3
}
no_restart() { # OLD-PID SECONDS
  sleep "$2"
  [ "$(wm)" = "$1" ]
}
running_gen() { readlink -f "/proc/$(wm)/exe" | sed 's#.*/generations/\([^/]*\)/bin/niruwm#\1#'; }
same_state() {
  ctl tag 1 >/dev/null
  run xdotool windowactivate "$(win W1b)" 2>/dev/null || :
  sleep 0.5
  AFTER=$(snapshot)
  if [ "$AFTER" != "$BEFORE" ]; then
    printf '%s\n' "$AFTER" > "$T/after"
    diff "$T/before" "$T/after" || :
    fail "$1: window state changed"
  fi
}

# ── 1. Reload after the unlock ─────────────────────────────────────────────
OLD=$(wm)
switch_to B
mark 0.15.44
cycle
wait_restart "$OLD" 15 || fail "1: no reload after the unlock"
[ "$(running_gen)" = B ] || fail "1: running generation $(running_gen), not B"
same_state "1"
grep -qxF 'NIRUX updated to 0.15.44: desktop reloaded | Open windows, workspaces and layouts are kept.' "$T/notices" ||
  fail "1: no reload notice"
[ ! -e "$MARKER" ] || fail "1: the marker is still there"
[ ! -e "$G/reload-running" ] || fail "1: the claimed marker is still there"
grep -qx 'result ok' "$G/reload-last" || fail "1: reload-last: $(cat "$G/reload-last")"
ok "1. reload after the unlock: generation B, every window kept, notice shown"

# ── 2. Never twice ─────────────────────────────────────────────────────────
OLD=$(wm)
cycle
no_restart "$OLD" 6 || fail "2: a second unlock restarted again"
[ "$(grep -c 'desktop reloaded' "$T/notices")" = 1 ] || fail "2: more than one notice"
ok "2. the next unlock restarts nothing"

# ── 3. A stale marker ──────────────────────────────────────────────────────
OLD=$(wm)
mark 0.15.44 1000
cycle
no_restart "$OLD" 6 || fail "3: a stale marker restarted the manager"
[ ! -e "$MARKER" ] || fail "3: the stale marker was not removed"
ok "3. a marker older than the manager is removed, nothing restarts"

# ── 4. A busy desktop waits ────────────────────────────────────────────────
OLD=$(wm)
switch_to A
mark 0.15.45
ctl mode set meeting >/dev/null || fail "4: mode set meeting failed"
sleep 0.5
cycle
no_restart "$OLD" 6 || fail "4: reloaded in meeting mode"
[ -e "$MARKER" ] || fail "4: the marker went away while waiting"
st=$(ctl auto-reload status)
printf '%s\n' "$st" | grep -q 'would wait (the desktop is in meeting mode' || fail "4: status: $st"
ctl mode default >/dev/null
sleep 0.5
# A fullscreen window on the shown workspace waits too.
run xdotool windowactivate "$(win W1a)" 2>/dev/null || :
sleep 0.3
ctl tag 1 >/dev/null
ctl "do" toggle_fullscreen >/dev/null || fail "4: toggle_fullscreen failed"
sleep 0.5
st=$(ctl auto-reload status)
case "$st" in *"a fullscreen window is shown"*) ;; *) fail "4: fullscreen not seen: $st $(prop _NIRUWM_STATE)" ;; esac
cycle
no_restart "$OLD" 6 || fail "4: reloaded with a fullscreen window"
ctl "do" toggle_fullscreen >/dev/null || fail "4: toggle_fullscreen off failed"
sleep 0.5
st=$(ctl auto-reload status)
case "$st" in *"would reload at the next unlock"*) ;; *) fail "4: still waiting after fullscreen ended: $st" ;; esac
# REAPER running (a stand-in process entry) waits too.
mkdir -p "$T/proc/4242"
echo reaper > "$T/proc/4242/comm"
st=$(ctl auto-reload status)
case "$st" in *"REAPER is running"*) ;; *) fail "4: REAPER not seen: $st" ;; esac
cycle
no_restart "$OLD" 6 || fail "4: reloaded while REAPER runs"
rm -rf "$T/proc/4242"
ok "4. meeting mode, a fullscreen window and REAPER make it wait; status says why"
cycle
wait_restart "$OLD" 15 || fail "4: no reload once the desktop was free"
[ "$(running_gen)" = A ] || fail "4: running generation $(running_gen), not A"
same_state "4"
grep -qF 'NIRUX updated to 0.15.45: desktop reloaded' "$T/notices" || fail "4: no notice for 0.15.45"
ok "4. reloaded at the next unlock after the desktop was free"

# ── 5. auto_reload = "idle" ────────────────────────────────────────────────
# Read at the start and at each unlock: one unlock with nothing waiting.
settings 'auto_reload = "idle"' 'auto_reload_idle_minutes = 2'
cycle
sleep 1
OLD=$(wm)
switch_to B
mark 0.15.46
# NIRUWM_RELOAD_IDLE_TEST: one look a second, a minute counts a second.
wait_restart "$OLD" 20 || fail "5: no reload after the idle time"
[ "$(running_gen)" = B ] || fail "5: running generation $(running_gen), not B"
same_state "5"
grep -qF 'NIRUX updated to 0.15.46: desktop reloaded' "$T/notices" || fail "5: no notice for 0.15.46"
ok "5. auto_reload = idle: reloaded after the idle time, without an unlock"
# Input keeps it from coming.
OLD=$(wm)
switch_to A
mark 0.15.47
n=0
while [ "$n" -lt 8 ]; do run xdotool mousemove_relative 1 0; sleep 0.5; n=$((n + 1)); done
[ "$(wm)" = "$OLD" ] || fail "5: reloaded while the user was busy"
wait_restart "$OLD" 20 || fail "5: no reload once input stopped: $(ctl auto-reload status)"
ok "5. not while there is input; reloaded once it stopped"

# ── 6. auto_reload = "off" ─────────────────────────────────────────────────
settings 'auto_reload = "off"'
OLD=$(wm)
switch_to B
mark 0.15.48
cycle
no_restart "$OLD" 6 || fail "6: reloaded with auto_reload = off"
st=$(ctl auto-reload status)
printf '%s\n' "$st" | grep -q '^auto_reload: off' || fail "6: status: $st"
printf '%s\n' "$st" | grep -q 'would wait (auto_reload = off)' || fail "6: status: $st"
ok "6. auto_reload = off: nothing, status says so"

# ── 7. The first update: an older NIRUWM and the new niructl ──────────────
settings 'auto_reload = "unlock"'
# A newer manager starts the reload itself; tip --auto leaves it alone.
# (Tips off: this test home has no tips catalogue.)
ctl tip off >/dev/null 2>&1 || fail "7: tip off failed"
out=$(ctl tip --auto 2>&1) || fail "7: tip --auto failed: $out"
no_restart "$OLD" 4 || fail "7: tip --auto reloaded under a manager with its own hook"
if [ -n "$OLD_NIRUWM" ]; then
  # Generation O: the older NIRUWM (no reload hook), today's helpers. Its
  # unlock hook runs `niructl tip --auto` 20 s after the unlock.
  rm -f "$MARKER"
  O="$G/generations/O/bin"
  mkdir -p "$O"
  cp -P "$G/generations/B/bin/"* "$O/"
  cp "$OLD_NIRUWM" "$O/niruwm"
  switch_to O
  ctl restart-wm >/dev/null || fail "7: could not start the older manager"
  sleep 3
  [ "$(running_gen)" = O ] || fail "7: the older manager is not running"
  OLD=$(wm)
  switch_to B
  mark 0.15.49
  cycle
  wait_restart "$OLD" 40 || fail "7: the older manager's tip --auto did not apply the reload: $(ctl auto-reload status)"
  [ "$(running_gen)" = B ] || fail "7: running generation $(running_gen), not B"
  same_state "7"
  grep -qF 'NIRUX updated to 0.15.49: desktop reloaded' "$T/notices" || fail "7: no notice for 0.15.49"
  ok "7. under an older NIRUWM, its unlock hook (niructl tip --auto) applies the reload"
else
  echo "SKIP 7. the older manager (give OLD_NIRUWM=PATH to an NIRUWM before 0.52)"
fi

echo "PASS auto reload"
