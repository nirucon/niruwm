#!/bin/sh
# The idle ladder follows the power source (NIRUWM 0.48).
#
# Usage: sh tests/idle-battery.sh BINDIR
#   BINDIR  release build directory (niruidle)
#
# Runs NIRUIDLE on a private Xvfb server with a fake power supply folder
# (NIRUIDLE_POWER_SUPPLY: a battery and a mains adapter whose `online` the
# test flips) and a six-second minute (NIRUIDLE_TEST_MINUTE), with stand-ins
# for niruscreensaver and nirulock that only record that they ran. [idle]:
# screensaver after 1 minute, lock 3 later, display off 3 after that on AC;
# 1 and 1 on battery. Checks:
#   - on AC the lock comes 3 minutes into the screensaver;
#   - unplugged while the screensaver shows, the battery's shorter lock
#     comes at once, long before AC's;
#   - the screensaver and the idle locker get NIRU_LAST_INPUT (the last
#     input, Unix seconds), so their AFK time counts from the last input;
#   - a lock by hand (another program's lock window) gets the display-off
#     delay counted from the lock: 1 minute on battery;
#   - plugged out while locked with the display on: dark at once;
#   - a session inhibition (`_NIRU_IDLE_INHIBIT`, what studio mode and
#     presenting set) holds the screensaver back and lights a dark lock.
#
# Needs: Xvfb, xdotool, xprop, xwininfo. Takes about two minutes. Never touches
# DISPLAY :0, the real HOME or /sys.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu

BINDIR=$(CDPATH='' cd -- "${1:?usage: idle-battery.sh BINDIR}" && pwd)
DISP=${IDLE_TEST_DISPLAY:-:94}
NUM=${DISP#:}
MINUTE=6

T=$(mktemp -d "${TMPDIR:-/tmp}/niruidle-battery.XXXXXX")
H="$T/home"
POWER="$T/power"
mkdir -p "$H/.config/niruwm" "$T/bin" "$T/run" "$POWER/BAT0" "$POWER/AC"
chmod 700 "$T/run"
EVENTS="$T/events"
: > "$EVENTS"
echo Battery > "$POWER/BAT0/type"
echo Mains > "$POWER/AC/type"
echo 1 > "$POWER/AC/online"

XVFB=""
IDLE=""
fail() {
  echo "FAIL $*"
  echo "--- niruidle log ---"; cat "$T/idle.log" 2>/dev/null || :
  echo "--- events ---"; cat "$EVENTS" 2>/dev/null || :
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

# Stand-ins: they record when they start and what they were told.
cat > "$T/bin/niruscreensaver" <<EOF
#!/bin/sh
echo "saver \$(date +%s) \${NIRU_LAST_INPUT:-none}" >> "$EVENTS"
exec sleep 100000
EOF
cat > "$T/bin/nirulock" <<EOF
#!/bin/sh
echo "lock \$(date +%s) \${NIRU_LAST_INPUT:-none}" >> "$EVENTS"
exec sleep 100000
EOF
cp "$BINDIR/niruidle" "$T/bin/"
chmod 755 "$T/bin"/*

cat > "$H/.config/niruwm/config.toml" <<EOF
[idle]
screensaver_timeout = 1
lock_after_screensaver = 3
dpms_off_after_lock = 3
lock_after_screensaver_battery = 1
dpms_off_after_lock_battery = 1
honor_app_inhibit = false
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

plug() { echo "$1" > "$POWER/AC/online"; }
# Input: the X server's idle clock and NIRUIDLE's start from here.
touch_input() { x xdotool mousemove "$1" "$1"; }
start_idle() {
  : > "$T/idle.log"
  (exec env -i HOME="$H" DISPLAY="$DISP" PATH="$T/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" \
    LANG=C.UTF-8 NIRUIDLE_POWER_SUPPLY="$POWER" NIRUIDLE_TEST_MINUTE=$MINUTE \
    "$T/bin/niruidle") >>"$T/idle.log" 2>&1 &
  IDLE=$!
  START=$(date +%s)
}
stop_idle() {
  kill "$IDLE" 2>/dev/null || :
  wait "$IDLE" 2>/dev/null || :
  IDLE=""
  pkill -f "$T/bin/niruscreensaver" 2>/dev/null || :
  pkill -f "$T/bin/nirulock" 2>/dev/null || :
  x xprop -root -remove _NIRU_LOCK_READY 2>/dev/null || :
  x xprop -root -remove _NIRU_IDLE_INHIBIT 2>/dev/null || :
  : > "$EVENTS"
}
# Seconds from START until PATTERN is in the log (fails after LIMIT).
wait_log() { # PATTERN LIMIT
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
lock_by_hand() { x xprop -root -f _NIRU_LOCK_READY 32c -set _NIRU_LOCK_READY "$(printf '%d' "$ROOT")"; }

# 1. On AC: screensaver at 1 min (6 s), lock 3 min (18 s) later.
plug 1
touch_input 10
before=$(date +%s)
start_idle
wait_log "on AC" 5 >/dev/null
s=$(wait_event saver 12)
l=$(wait_event lock 40)
[ "$l" -ge 22 ] || fail "AC: the lock came after $l s, before AC's 24 s"
since=$(awk '/^saver/ { print $3; exit }' "$EVENTS")
[ "$since" != none ] || fail "the screensaver was not told the last input"
[ "$since" -ge $((before - 1)) ] && [ "$since" -le $((before + 2)) ] ||
  fail "NIRU_LAST_INPUT $since is not the last input ($before)"
lsince=$(awk '/^lock/ { print $3; exit }' "$EVENTS")
[ "$lsince" != none ] && [ $((lsince - since)) -le 1 ] && [ $((since - lsince)) -le 1 ] ||
  fail "the idle lock's NIRU_LAST_INPUT $lsince differs from the screensaver's $since"
ok "AC: screensaver after $s s, lock after $l s; both told the last input"
stop_idle

# 2. Unplugged while the screensaver shows: the battery's lock (12 s) is
#    already due or nearly, long before AC's 24 s.
plug 1
touch_input 20
start_idle
wait_event saver 12 >/dev/null
sleep 7
plug 0
l=$(wait_event lock 20)
[ "$l" -lt 20 ] || fail "unplugged mid-chain: the lock came after $l s (AC would be 24)"
wait_log "power: screen after 1 min, lock 1 min later" 20 >/dev/null
ok "unplugged during the screensaver: lock after $l s"
stop_idle

# 3. A lock by hand on battery: the display goes off 1 min (6 s) later.
plug 0
touch_input 30
start_idle
lock_by_hand
d=$(wait_log "s: display off" 20)
[ "$d" -ge 5 ] || fail "battery: dark $d s after a lock by hand, before 6 s"
grep -q "^saver\|^lock" "$EVENTS" && fail "a screensaver or a second lock started over a lock by hand"
ok "lock by hand on battery: display off after $d s"
stop_idle

# 4. Locked by hand on AC (dark after 18 s), unplugged at 9 s: dark at once.
plug 1
touch_input 40
start_idle
lock_by_hand
sleep 9
grep -qF "s: display off" "$T/idle.log" && fail "AC: dark before 18 s"
plug 0
d=$(wait_log "s: display off" 16)
[ "$d" -lt 16 ] || fail "unplugged while locked: dark only after $d s"
ok "unplugged while locked: display off after $d s"

# 5. A session inhibition (studio mode, presenting) lights the dark lock
#    and holds the ladder; the screensaver comes again once it ends.
x xprop -root -f _NIRU_IDLE_INHIBIT 8s -set _NIRU_IDLE_INHIBIT studio
wait_log "idle inhibition on (session)" 30 >/dev/null
x xprop -root -remove _NIRU_LOCK_READY
sleep 9
grep -q "^saver" "$EVENTS" && fail "the screensaver started during a session inhibition"
x xprop -root -remove _NIRU_IDLE_INHIBIT
wait_log "idle inhibition off" 60 >/dev/null
wait_event saver 80 >/dev/null
ok "a session inhibition holds the ladder; the screensaver returns after it"
stop_idle

echo "PASS idle ladder follows the power source"
