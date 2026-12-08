#!/bin/sh
# Frugal mode through `niructl session`: on battery the root property
# _NIRUX_FRUGAL is set and the compositor stops; on AC the property goes
# and the same compositor command line comes back. `[battery] frugal = false`
# keeps everything as it is. Each change is said on screen once (a NIRUX
# notice through notify-send, opening its setting); `[notices]
# auto_changes = false` keeps it quiet.
#
# Usage: sh tests/frugal.sh /absolute/path/to/niructl
# Runs a private Xvfb (FRUGAL_TEST_DISPLAY, default :93) and a fixture power
# supply. Needs Xvfb and xprop; the compositor part needs picom.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: frugal.sh /absolute/path/to/niructl}
D=${FRUGAL_TEST_DISPLAY:-:93}
command -v Xvfb >/dev/null 2>&1 && command -v xprop >/dev/null 2>&1 \
  || { echo 'frugal: not-run (Xvfb or xprop absent)'; exit 0; }
T=$(mktemp -d)
XPID=""; DAEMON=""
cleanup() {
  [ -z "$DAEMON" ] || kill "$DAEMON" 2>/dev/null || :
  for p in $(picoms); do kill "$p" 2>/dev/null || :; done
  [ -z "$XPID" ] || kill "$XPID" 2>/dev/null || :
  rm -rf "$T"
}
# The picom processes of this display only.
picoms() {
  for p in $(pgrep -x -u "$(id -u)" picom 2>/dev/null || :); do
    { tr '\0' '\n' < "/proc/$p/environ"; } 2>/dev/null | grep -qx "DISPLAY=$D" && echo "$p"
  done
  :
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL $*"; echo '--- daemon log'; cat "$T/daemon.log" 2>/dev/null || :; exit 1; }

Xvfb "$D" -screen 0 1024x768x24 -nolisten tcp >/dev/null 2>&1 & XPID=$!
export DISPLAY=$D HOME=$T/home XDG_RUNTIME_DIR=$T/run XDG_CONFIG_HOME=$T/config \
  XDG_STATE_HOME=$T/state NIRUCTL_POWER_SUPPLY=$T/supply
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/niruwm" "$T/supply/BAT0" "$T/supply/AC" "$T/bin"
# A notify-send that writes down every notice (one line, arguments joined).
cat > "$T/bin/notify-send" <<SEND
#!/bin/sh
printf '%s|' "\$@" >> "$T/notices"; echo >> "$T/notices"
SEND
chmod +x "$T/bin/notify-send"
export PATH="$T/bin:$PATH"
notices() { grep -c "$1" "$T/notices" 2>/dev/null || :; }
chmod 700 "$XDG_RUNTIME_DIR"
printf 'Battery\n' > "$T/supply/BAT0/type"
printf 'System\n' > "$T/supply/BAT0/scope"
printf 'Mains\n' > "$T/supply/AC/type"
plug() { printf '%s\n' "$1" > "$T/supply/AC/online"; }
prop() { xprop -root _NIRUX_FRUGAL 2>/dev/null | sed -n 's/.*= "\(.*\)"/\1/p'; }
until_true() {
  i=0
  until eval "$1"; do
    i=$((i + 1)); [ "$i" -gt 100 ] && fail "waited for: $2"
    sleep 0.1
  done
}
i=0
until xprop -root >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -gt 100 ] && fail 'Xvfb did not start'; sleep 0.1; done

HAVE_PICOM=0
if command -v picom >/dev/null 2>&1; then
  picom --backend xrender --no-vsync >/dev/null 2>&1 &
  until_true '[ -n "$(picoms)" ]' 'picom to start'
  HAVE_PICOM=1
fi

plug 1
"$BIN" session --quiet --no-sleep-lock --only frugal > "$T/daemon.log" 2>&1 & DAEMON=$!
sleep 1
[ -z "$(prop)" ] || fail 'frugal on AC'
"$BIN" frugal | grep -q '^frugal: off (on ac' || fail "status on AC: $("$BIN" frugal)"
echo 'PASS: on AC nothing changes'

plug 0
until_true '[ "$(prop)" = 1 ]' '_NIRUX_FRUGAL on battery'
"$BIN" frugal | grep -q '^frugal: on (on battery' || fail "status on battery: $("$BIN" frugal)"
if [ "$HAVE_PICOM" = 1 ]; then
  until_true '[ -z "$(picoms)" ]' 'the compositor to stop on battery'
fi
echo 'PASS: on battery the property is set and the compositor stops'
until_true '[ "$(notices "Frugal mode on: on battery")" = 1 ]' 'one notice that frugal mode is on'
grep "Frugal mode on" "$T/notices" | grep -q 'x-nirux.auto|.*string:x-nirux-open:nirusettings --show niruwm:battery.frugal|' \
  || fail "the notice lacks its category or settings hint: $(cat "$T/notices")"
echo 'PASS: frugal mode on is said once, with its setting'

plug 1
until_true '[ -z "$(prop)" ]' '_NIRUX_FRUGAL cleared on AC'
if [ "$HAVE_PICOM" = 1 ]; then
  until_true '[ -n "$(picoms)" ]' 'the compositor to come back on AC'
  p=$(picoms | head -n1)
  tr '\0' ' ' < "/proc/$p/cmdline" | grep -q -- '--backend xrender --no-vsync' \
    || fail 'the compositor came back with another command line'
fi
echo 'PASS: on AC the property goes and the compositor comes back as it was'
until_true '[ "$(notices "Frugal mode off: on AC")" = 1 ]' 'one notice that frugal mode is off'
[ "$(notices "Frugal mode on")" = 1 ] || fail 'frugal mode on was said again'

kill "$DAEMON"; wait "$DAEMON" 2>/dev/null || :; DAEMON=""
printf '[battery]\nfrugal = false\n' > "$XDG_CONFIG_HOME/niruwm/config.toml"
plug 0
"$BIN" session --quiet --no-sleep-lock --only frugal > "$T/daemon.log" 2>&1 & DAEMON=$!
sleep 1
[ -z "$(prop)" ] || fail 'frugal although [battery] frugal = false'
"$BIN" frugal | grep -qx 'frugal: off (\[battery\] frugal = false)' || fail "status when off: $("$BIN" frugal)"
[ "$HAVE_PICOM" = 0 ] || [ -n "$(picoms)" ] || fail 'the compositor stopped although frugal = false'
echo 'PASS: [battery] frugal = false keeps everything'

kill "$DAEMON"; wait "$DAEMON" 2>/dev/null || :; DAEMON=""
printf '[notices]\nauto_changes = false\n' > "$XDG_CONFIG_HOME/niruwm/config.toml"
: > "$T/notices"
plug 1
"$BIN" session --quiet --no-sleep-lock --only frugal > "$T/daemon.log" 2>&1 & DAEMON=$!
sleep 1
plug 0
until_true '[ "$(prop)" = 1 ]' '_NIRUX_FRUGAL on battery with quiet notices'
sleep 0.5
[ ! -s "$T/notices" ] || fail "a notice although [notices] auto_changes = false: $(cat "$T/notices")"
grep -q 'not shown' "$T/daemon.log" || fail 'the log does not say the notice was kept quiet'
echo 'PASS: [notices] auto_changes = false keeps the change quiet'
echo 'PASS: frugal mode follows the power source'
