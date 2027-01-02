#!/bin/sh
# Studio mode and the real-time shield keep the animated screensaver off.
#
# Usage: sh tests/idle-studio.sh BINDIR
#   BINDIR  release build directory (niruidle)
#
# Runs NIRUIDLE on a private Xvfb server with a six-second minute
# (NIRUIDLE_TEST_MINUTE): screensaver after 1 minute, lock 1 later, display
# off 1 after the lock. Studio mode is the root property `_NIRUWM_STUDIO`
# ("on"), here without `_NIRU_IDLE_INHIBIT`, as with `[studio] idle = false`;
# the shield is its state file in XDG_RUNTIME_DIR. Checks:
#   - studio off: the screensaver comes as usual;
#   - studio on: a plain blank instead, and the lock and display-off still
#     come on time;
#   - a screensaver already up stops when studio mode turns on;
#   - the shield alone (`niructl studio shield apply`, perf-gate --shield)
#     does the same;
#   - `[studio] screensaver = true` brings the screensaver back.
#
# Needs: Xvfb, xdotool, xprop, xwininfo. Takes about a minute and a half.
# Never touches DISPLAY :0 or the real HOME.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu

BINDIR=$(CDPATH='' cd -- "${1:?usage: idle-studio.sh BINDIR}" && pwd)
DISP=${IDLE_TEST_DISPLAY:-:95}
NUM=${DISP#:}
MINUTE=6

T=$(mktemp -d "${TMPDIR:-/tmp}/niruidle-studio.XXXXXX")
H="$T/home"
mkdir -p "$H/.config/niruwm" "$T/bin" "$T/run"
chmod 700 "$T/run"
EVENTS="$T/events"
: > "$EVENTS"
SHIELD="$T/run/niruwm-shield-_${NUM}.state"

XVFB=""
IDLE=""
fail() {
  echo "FAIL $*" >&2
  echo "--- niruidle log ---" >&2; cat "$T/idle.log" >&2 2>/dev/null || :
  echo "--- events ---" >&2; cat "$EVENTS" >&2 2>/dev/null || :
  exit 1
}
ok() { echo "OK   $*"; }
cleanup() {
  [ -z "$IDLE" ] || kill "$IDLE" 2>/dev/null || :
  sleep 0.3
  pkill -f "$T" 2>/dev/null || :
  [ -z "$XVFB" ] || kill "$XVFB" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM

cat > "$T/bin/niruscreensaver" <<EOF
#!/bin/sh
echo "saver \$\$ \$(date +%s)" >> "$EVENTS"
exec sleep 100000
EOF
cat > "$T/bin/nirulock" <<EOF
#!/bin/sh
echo "lock \$(date +%s)" >> "$EVENTS"
exec sleep 100000
EOF
cp "$BINDIR/niruidle" "$T/bin/"
chmod 755 "$T/bin"/*

config() { # SCREENSAVER (true/false, "" leaves the key out)
  {
    printf '[idle]\nscreensaver_timeout = 1\nlock_after_screensaver = 1\n'
    printf 'dpms_off_after_lock = 1\nhonor_app_inhibit = false\n'
    if [ -n "$1" ]; then printf '\n[studio]\nscreensaver = %s\n' "$1"; fi
  } > "$H/.config/niruwm/config.toml"
}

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

studio() { x xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO "$1"; }
touch_input() { x xdotool mousemove "$1" "$1"; }
start_idle() {
  : > "$T/idle.log"
  : > "$EVENTS"
  (exec env -i HOME="$H" DISPLAY="$DISP" PATH="$T/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" \
    LANG=C.UTF-8 NIRUIDLE_TEST_MINUTE=$MINUTE "$T/bin/niruidle") >>"$T/idle.log" 2>&1 &
  IDLE=$!
  START=$(date +%s)
}
stop_idle() {
  kill "$IDLE" 2>/dev/null || :
  wait "$IDLE" 2>/dev/null || :
  IDLE=""
  pkill -f "$T/bin/nirulock" 2>/dev/null || :
  pkill -f "$T/bin/niruscreensaver" 2>/dev/null || :
  rm -f "$SHIELD"
  studio off
}
wait_log() { # PATTERN LIMIT (seconds from START)
  while ! grep -qF -- "$1" "$T/idle.log"; do
    [ $(($(date +%s) - START)) -le "$2" ] || fail "no '$1' in the niruidle log within $2 s"
    sleep 0.2
  done
  echo $(($(date +%s) - START))
}
wait_event() { # NAME LIMIT
  while ! grep -q "^$1 " "$EVENTS"; do
    [ $(($(date +%s) - START)) -le "$2" ] || fail "no $1 within $2 s"
    sleep 0.2
  done
  echo $(($(date +%s) - START))
}
no_saver() { ! grep -q "^saver " "$EVENTS"; }

studio off

# 1. Studio off: the screensaver as usual.
config ""
touch_input 10
start_idle
t=$(wait_event saver 15)
ok "studio off: screensaver after $t s"
stop_idle

# 2. Studio on: a plain blank at 1 minute, the lock and the dark on time.
studio on
touch_input 20
start_idle
wait_log "studio mode on: a plain blank instead of the screensaver" 10 >/dev/null
t=$(wait_log "s: blank" 15)
[ "$t" -ge 5 ] || fail "blanked after $t s, before the 6 s screensaver time"
t=$(wait_event lock 20)
[ "$t" -ge 11 ] || fail "locked after $t s, before the 12 s lock time"
no_saver || fail "the screensaver started while studio mode was on"
ok "studio on: a blank instead of the screensaver, lock after $t s"
stop_idle

# 3. A screensaver already up stops when studio mode turns on.
touch_input 30
start_idle
wait_event saver 15 >/dev/null
pid=$(awk '/^saver / { print $2; exit }' "$EVENTS")
kill -0 "$pid" 2>/dev/null || fail "the screensaver stand-in is not running"
studio on
wait_log "studio mode: screensaver stopped, blank" 25 >/dev/null
! kill -0 "$pid" 2>/dev/null || fail "the screensaver still runs with studio mode on"
ok "a running screensaver stops when studio mode turns on"
stop_idle

# 4. The shield alone (no studio mode) keeps it off too.
: > "$SHIELD"
touch_input 40
start_idle
wait_log "studio mode on: a plain blank" 10 >/dev/null
wait_log "s: blank" 15 >/dev/null
sleep 2
no_saver || fail "the screensaver started while the shield was applied"
ok "the real-time shield alone: a blank instead of the screensaver"
stop_idle

# 5. `[studio] screensaver = true`: the screensaver as before.
config true
studio on
touch_input 50
start_idle
wait_log "studio mode on: the screensaver as usual" 10 >/dev/null
t=$(wait_event saver 15)
ok "[studio] screensaver = true: the screensaver after $t s"
stop_idle

echo "PASS studio mode keeps the screensaver off"
