#!/bin/sh
# A connected screen is never left without a picture while nothing else
# shows the desktop: the display watcher lights it, with automatic switching
# off (the default) and on. Xvfb ignores a CRTC being turned off, so this
# runs a private Xorg with the dummy driver (xserver-xorg-video-dummy) as the
# calling user, without input devices or a VT; it skips when that driver is
# not installed. Its own process group: whatever it starts ends with it.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: display-dark.sh /absolute/path/to/niructl}
XORG=
for candidate in /usr/lib/xorg/Xorg /usr/libexec/Xorg; do
  [ -x "$candidate" ] && XORG=$candidate && break
done
if [ -z "$XORG" ] || ! ls /usr/lib/xorg/modules/drivers/dummy_drv.so /usr/lib*/xorg/modules/drivers/dummy_drv.so >/dev/null 2>&1; then
  echo "SKIP: Xorg with the dummy driver is not installed"
  exit 0
fi
command -v xrandr >/dev/null || { echo "SKIP: xrandr is not installed"; exit 0; }
T=$(mktemp -d)
PIDS=""
cleanup() {
  for p in $PIDS; do kill "$p" 2>/dev/null || :; done
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL: $*" >&2; cat "$T/watch.log" >&2 2>/dev/null || :; exit 1; }
export HOME=$T/home XDG_CONFIG_HOME=$T/home/.config XDG_STATE_HOME=$T/state \
  XDG_DATA_HOME=$T/data XDG_RUNTIME_DIR=$T/run DISPLAY=:${NIRUWM_DARK_DISPLAY:-84}
mkdir -p "$XDG_CONFIG_HOME/niruwm" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
# No lid on this machine as far as the watcher knows.
echo open > "$T/lid"
export NIRUX_DISPLAY_LID_FILE=$T/lid

cat > "$T/dummy.conf" <<'CONF'
Section "ServerFlags"
  Option "AutoAddDevices" "false"
  Option "AutoEnableDevices" "false"
  Option "DontVTSwitch" "true"
EndSection
Section "Device"
  Identifier "dummy"
  Driver "dummy"
  VideoRam 256000
EndSection
Section "Monitor"
  Identifier "monitor"
  HorizSync 5.0-1000.0
  VertRefresh 5.0-200.0
EndSection
Section "Screen"
  Identifier "screen"
  Device "dummy"
  Monitor "monitor"
  DefaultDepth 24
  SubSection "Display"
    Depth 24
    Virtual 8192 4096
  EndSubSection
EndSection
CONF
# Xorg takes -config relative to the directory it runs in when not root.
(cd "$T" && exec "$XORG" "$DISPLAY" -config dummy.conf -logfile "$T/xorg.log" \
  -nolisten tcp -noreset -novtswitch -sharevts) >/dev/null 2>&1 &
PIDS="$PIDS $!"
i=0
until xrandr --query >/dev/null 2>&1; do
  i=$((i + 1)); [ "$i" -lt 100 ] || { cat "$T/xorg.log"; fail "Xorg did not start"; }
  sleep 0.1
done
output=$(xrandr --query | awk '/ connected/ { print $1; exit }')
[ -n "$output" ] || fail "the dummy server has no connected output"
lit() { xrandr --query | grep -q "^$output connected [^(]*[0-9]x[0-9]*+"; }
wait_lit() {
  i=0
  until lit; do
    i=$((i + 1)); [ "$i" -lt 80 ] || return 1
    sleep 0.1
  done
}
lit || fail "$output is not lit at start"

# 1. Automatic switching off (the default): the watcher still lights the
#    only screen when it goes dark.
"$BIN" display watch > "$T/watch.log" 2>&1 &
PIDS="$PIDS $!"
sleep 1.5
xrandr --output "$output" --off
lit && fail "xrandr --off did not turn $output off"
wait_lit || fail "automatic off: the watcher did not light the dark screen"
grep -q 'no screen shows the desktop' "$T/watch.log" || fail "the watcher did not say why it acted"
echo "PASS: automatic off, a dark session is lit again"

# 2. A layout change that leaves a screen lit is the user's: kept.
mode=$(xrandr --query | awk -v o="$output" '$1 == o { getline; print $1; exit }')
other=$(xrandr --query | awk -v o="$output" '$1 == o { getline; getline; print $1; exit }')
xrandr --output "$output" --mode "$other"
sleep 2
xrandr --query | grep -q "^$output connected [^(]*${other}+" || fail "a manual mode change was undone"
xrandr --output "$output" --mode "$mode"
echo "PASS: a manual change that leaves a screen lit is kept"

# 3. Automatic switching on: the same.
"$BIN" display automatic on > /dev/null
sleep 1.5
xrandr --output "$output" --off
wait_lit || fail "automatic on: the watcher did not light the dark screen"
echo "PASS: automatic on, a dark session is lit again"
echo "display dark PASS"
