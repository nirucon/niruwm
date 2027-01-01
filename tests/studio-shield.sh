#!/bin/sh
# 0.60: studio mode's real-time shield on real processes. Desktop programs
# get nice 10 and leave the audio core, the user manager's app and
# background slices a low CPU weight (a fake cgroup tree here); audio
# programs are left alone; everything comes back exactly with `studio off`,
# and a shield left by a crash comes back when a session daemon starts.
#
# Usage: sh tests/studio-shield.sh /absolute/path/to/niructl
# Only processes this test starts are touched (NIRUWM_SHIELD_ONLY_UNDER).
# Part 2 runs a private Xvfb (STUDIO_TEST_DISPLAY, default :96) and needs
# Xvfb and xprop; without them only part 1 runs.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: studio-shield.sh /absolute/path/to/niructl}
D=${STUDIO_TEST_DISPLAY:-:96}
T=$(mktemp -d)
XPID=""; DAEMON=""; PIDS=""
cleanup() {
  for p in $PIDS; do kill "$p" 2>/dev/null || :; done
  [ -z "$DAEMON" ] || kill "$DAEMON" 2>/dev/null || :
  [ -z "$XPID" ] || kill "$XPID" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL $*"; echo '--- daemon log'; cat "$T/daemon.log" 2>/dev/null || :; echo '--- state'; cat "$T/shield.state" 2>/dev/null || :; exit 1; }

export HOME=$T/home XDG_RUNTIME_DIR=$T/run XDG_CONFIG_HOME=$T/config XDG_STATE_HOME=$T/state
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/niruwm" "$T/bin" "$T/cg/app.slice" "$T/cg/background.slice" "$T/cg/session.slice"
chmod 700 "$XDG_RUNTIME_DIR"
for s in app background session; do echo 100 > "$T/cg/$s.slice/cpu.weight"; done
cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<'EOF'
[studio]
dnd = false
compositor = false
power_profile = ""
xrun_watch = false
auto_enable = false
pipewire_quantum = 0
shield = true
shield_cpus = "0"
shield_exempt = ["myjackapp"]

[battery]
auto_profile = false
frugal = false
EOF
export NIRUWM_SHIELD_ONLY_UNDER=$$ NIRUWM_SHIELD_CGROUP=$T/cg NIRUWM_SHIELD_STATE=$T/shield.state

SLEEP=$(command -v sleep)
# Programs with the names of audio programs. Not a copy of sleep: where
# sleep is a multi-call binary (uutils, busybox) a copy named otherwise
# exits at once. A copy of the shell blocks on a FIFO, without children.
SH=$(readlink -f "$(command -v sh)")
mkfifo "$T/hold"
cp "$SH" "$T/bin/wireplumber"
cp "$SH" "$T/bin/myjackapp"
nice_of() { ps -o ni= -p "$1" | tr -d ' '; }
cpus_of() { sed -n 's/^Cpus_allowed_list:[[:space:]]*//p' "/proc/$1/status"; }
weight() { tr -d ' \n' < "$T/cg/$1.slice/cpu.weight"; }
LIMIT=$(sed -n 's/^Max nice priority[[:space:]]*\([0-9]*\).*/\1/p' /proc/self/limits)
ALL=$(cpus_of $$)
NCPU=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)
start() { "$@" & PIDS="$PIDS $!"; LAST=$!; }

start sleep 600; DESK=$LAST
start "$T/bin/wireplumber" -c "read x < $T/hold"; AUDIO=$LAST
start "$T/bin/myjackapp" -c "read x < $T/hold"; EXTRA=$LAST
BEFORE=$(cpus_of "$DESK")

check_lowered() { # $1 = where
  if [ "${LIMIT:-0}" -ge 20 ]; then
    [ "$(nice_of "$DESK")" = 10 ] || fail "$1: the desktop program has nice $(nice_of "$DESK")"
  else
    [ "$(nice_of "$DESK")" = 0 ] || fail "$1: reniced without a nice limit"
    grep -q RLIMIT_NICE "$T/shield.state" || fail "$1: no note about the nice limit"
  fi
  if [ "$NCPU" -ge 3 ]; then
    case ",$(cpus_of "$DESK")," in
      *,0,*|*,0-*) fail "$1: the desktop program still runs on CPU 0 ($(cpus_of "$DESK"))" ;;
    esac
  fi
  [ "$(weight app)" = 20 ] || fail "$1: app.slice weight $(weight app)"
  [ "$(weight background)" = 20 ] || fail "$1: background.slice weight $(weight background)"
  [ "$(weight session)" = 100 ] || fail "$1: session.slice was changed"
  for p in "$AUDIO" "$EXTRA"; do
    [ "$(nice_of "$p")" = 0 ] || fail "$1: audio program $p reniced"
    [ "$(cpus_of "$p")" = "$ALL" ] || fail "$1: audio program $p moved to $(cpus_of "$p")"
  done
}
check_back() { # $1 = where
  [ "$(nice_of "$DESK")" = 0 ] || fail "$1: nice $(nice_of "$DESK") after restore"
  [ "$(cpus_of "$DESK")" = "$BEFORE" ] || fail "$1: CPUs $(cpus_of "$DESK") after restore, not $BEFORE"
  [ "$(weight app)" = 100 ] || fail "$1: app.slice weight $(weight app) after restore"
  [ "$(weight background)" = 100 ] || fail "$1: background.slice weight $(weight background) after restore"
  [ ! -e "$T/shield.state" ] || fail "$1: the state file is left"
}

# ── Part 1: by hand, no display ─────────────────────────────────────────
"$BIN" studio shield status > "$T/s0" 2>&1 || fail "status: $(cat "$T/s0")"
grep -q 'shield: off' "$T/s0" || fail "status before: $(cat "$T/s0")"
"$BIN" studio shield apply > "$T/a" 2>&1 || fail "apply: $(cat "$T/a")"
check_lowered apply
"$BIN" studio shield status > "$T/s1" 2>&1
grep -q 'shield: on' "$T/s1" || fail "status: $(cat "$T/s1")"
grep -q 'app.slice CPU weight 20 (was 100)' "$T/s1" || fail "status slices: $(cat "$T/s1")"
# A program started later inherits the shielded values; applying again
# records it with the values from before, and restore gives them back.
start "$SLEEP" 601; LATER=$LAST
"$BIN" studio shield apply > /dev/null 2>&1
grep -q "^proc=$LATER|" "$T/shield.state" || fail "the later program is not recorded"
"$BIN" studio shield restore > "$T/r" 2>&1 || fail "restore: $(cat "$T/r")"
check_back restore
[ "$(nice_of "$LATER")" = 0 ] || fail "the later program kept nice $(nice_of "$LATER")"
"$BIN" studio shield restore > "$T/r2" 2>&1
grep -q 'nothing to put back' "$T/r2" || fail "a second restore: $(cat "$T/r2")"
echo 'PASS: apply lowers desktop programs and slices, leaves audio programs, restore puts back exactly'

# A value changed by hand meanwhile is left as it is.
"$BIN" studio shield apply > /dev/null 2>&1
echo 55 > "$T/cg/app.slice/cpu.weight"
"$BIN" studio shield restore > "$T/r3" 2>&1
[ "$(weight app)" = 55 ] || fail "a weight changed by hand was overwritten"
grep -q 'changed meanwhile' "$T/r3" || fail "no meanwhile line: $(cat "$T/r3")"
echo 100 > "$T/cg/app.slice/cpu.weight"
echo 'PASS: a value changed meanwhile is left alone'

# ── Part 2: studio mode and the session daemon ──────────────────────────
command -v Xvfb >/dev/null 2>&1 && command -v xprop >/dev/null 2>&1 \
  || { echo 'studio-shield: part 2 not-run (Xvfb or xprop absent)'; echo 'studio-shield: all passed'; exit 0; }
Xvfb "$D" -screen 0 1024x768x24 -nolisten tcp -noreset >/dev/null 2>&1 & XPID=$!
export DISPLAY=$D
i=0
until xprop -root >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -gt 100 ] && fail 'Xvfb did not start'; sleep 0.1; done
xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO off
until_true() {
  i=0
  until eval "$1"; do
    i=$((i + 1)); [ "$i" -gt 150 ] && fail "waited for: $2"
    sleep 0.1
  done
}

"$BIN" studio on > "$T/on" 2>&1 || fail "studio on: $(cat "$T/on")"
check_lowered 'studio on'
grep -q 'shield: on' "$T/on" || fail "studio on does not say: $(cat "$T/on")"
"$BIN" studio status > "$T/st" 2>&1
grep -q 'shield: on' "$T/st" || fail "studio status does not say: $(cat "$T/st")"
"$BIN" session --quiet --no-sleep-lock --only studio > "$T/daemon.log" 2>&1 & DAEMON=$!
start "$SLEEP" 602; LATER2=$LAST
until_true "grep -q '^proc=$LATER2|' '$T/shield.state'" 'the daemon to lower a program started later'
"$BIN" studio off > "$T/off" 2>&1 || fail "studio off: $(cat "$T/off")"
check_back 'studio off'
grep -q 'CPU weight 100 again' "$T/off" || fail "studio off does not say: $(cat "$T/off")"
echo 'PASS: studio on lowers, the daemon lowers programs started later, studio off puts back'

# A crash: the shield is on, the daemon dies and studio mode goes off
# without niructl (the switch set by hand). A new daemon puts it back.
kill "$DAEMON"; wait "$DAEMON" 2>/dev/null || :; DAEMON=""
"$BIN" studio on > /dev/null 2>&1
check_lowered 'second on'
xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO off
"$BIN" session --quiet --no-sleep-lock --only studio > "$T/daemon.log" 2>&1 & DAEMON=$!
until_true "[ ! -e '$T/shield.state' ]" 'the new daemon to put the shield back'
check_back 'daemon start'
grep -q 'left from before' "$T/daemon.log" || fail 'no log line for the leftover'
echo 'PASS: a shield left by a crash is put back when a session daemon starts'

# shield = false: studio mode leaves everything alone.
sed -i 's/^shield = true/shield = false/' "$XDG_CONFIG_HOME/niruwm/config.toml"
"$BIN" studio on > /dev/null 2>&1
[ "$(nice_of "$DESK")" = 0 ] || fail 'shield = false reniced'
[ ! -e "$T/shield.state" ] || fail 'shield = false wrote a state'
"$BIN" studio off > /dev/null 2>&1
echo 'PASS: shield = false changes nothing'
echo 'studio-shield: all passed'
