#!/bin/sh
# Studio mode's power profile and xrun watch through `niructl session`:
# on battery the profile is left alone and one notice asks for the charger;
# plugged in while studio mode is on, the AC profile (performance) comes and
# studio off puts the old one back. While it is on, one `pw-top -b` is read:
# more than 3 xruns in 30 s put one warning with buffer advice on the root
# window (_NIRUWM_XRUNS, for NIRUBAR's xruns module), which later bursts
# update and `niructl studio xruns dismiss` removes; studio off ends pw-top
# and the warning.
#
# Usage: sh tests/studio-power.sh /absolute/path/to/niructl
# Runs a private Xvfb (STUDIO_TEST_DISPLAY, default :94), a fixture power
# supply, and stand-ins for powerprofilesctl, pw-top, pw-metadata and
# notify-send. Needs Xvfb and xprop.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: studio-power.sh /absolute/path/to/niructl}
D=${STUDIO_TEST_DISPLAY:-:94}
command -v Xvfb >/dev/null 2>&1 && command -v xprop >/dev/null 2>&1 \
  || { echo 'studio-power: not-run (Xvfb or xprop absent)'; exit 0; }
T=$(mktemp -d)
XPID=""; DAEMON=""
cleanup() {
  [ -z "$DAEMON" ] || kill "$DAEMON" 2>/dev/null || :
  [ -z "$XPID" ] || kill "$XPID" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL $*"; echo '--- daemon log'; cat "$T/daemon.log" 2>/dev/null || :; echo '--- notices'; cat "$T/notices" 2>/dev/null || :; exit 1; }

Xvfb "$D" -screen 0 1024x768x24 -nolisten tcp -noreset >/dev/null 2>&1 & XPID=$!
export DISPLAY=$D HOME=$T/home XDG_RUNTIME_DIR=$T/run XDG_CONFIG_HOME=$T/config \
  XDG_STATE_HOME=$T/state NIRUCTL_POWER_SUPPLY=$T/supply PP_FIXTURE=$T
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/niruwm" "$T/supply/BAT0" "$T/supply/AC" "$T/bin"
chmod 700 "$XDG_RUNTIME_DIR"
# Only what this test is about: no DND, compositor or PipeWire buffer, and
# the old profile put back exactly (not the one the source would choose).
cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<'EOF'
[studio]
dnd = false
compositor = false
pipewire_quantum = 0
# The fake pw-top reports its xruns at once: count them from the start.
xrun_grace_seconds = 0
auto_enable = false

[battery]
auto_profile = false
frugal = false
EOF
cat > "$T/bin/notify-send" <<SEND
#!/bin/sh
printf '%s|' "\$@" >> "$T/notices"; echo >> "$T/notices"
SEND
cat > "$T/bin/powerprofilesctl" <<'EOF'
#!/bin/sh
set -eu
case "$1" in
  get) cat "$PP_FIXTURE/active" ;;
  list)
    printf '* %s:\n' "$(cat "$PP_FIXTURE/active")"
    printf '  performance:\n  balanced:\n  power-saver:\n'
    ;;
  set) printf '%s\n' "$2" > "$PP_FIXTURE/active" ;;
  *) exit 1 ;;
esac
EOF
# pw-top -b: a refresh every 0.2 s, the driver's ERR from a file.
cat > "$T/bin/pw-top" <<EOF
#!/bin/sh
[ "\${1:-}" = -b ] || exit 2
echo \$\$ > "$T/pw-top.pid"
while :; do
  echo 'S   ID  QUANT   RATE    WAIT    BUSY   W/Q   B/Q  ERR FORMAT           NAME'
  echo "R   49    256  48000  20.3us   8.4us  0.00  0.00 \$(cat "$T/err")    S32LE 2 48000 alsa_output.usb-Focusrite_Scarlett_4i4"
  echo "R   57      0      0   9.8us   4.3us  0.00  0.00 \$(cat "$T/err")    F32LE 2 48000  + REAPER"
  sleep 0.2
done
EOF
printf '#!/bin/sh\nexit 1\n' > "$T/bin/pw-metadata"
chmod +x "$T/bin/"*
export PATH="$T/bin:$PATH"
printf 'balanced\n' > "$T/active"
printf '40\n' > "$T/err"
printf 'Battery\n' > "$T/supply/BAT0/type"
printf 'System\n' > "$T/supply/BAT0/scope"
printf 'Mains\n' > "$T/supply/AC/type"
plug() { printf '%s\n' "$1" > "$T/supply/AC/online"; }
active() { cat "$T/active"; }
notices() { grep -c "$1" "$T/notices" 2>/dev/null || :; }
# The notices on one line (a body can have several).
flat() { tr '\n' ' ' < "$T/notices"; }
pw_top_running() { [ -f "$T/pw-top.pid" ] && kill -0 "$(cat "$T/pw-top.pid")" 2>/dev/null; }
until_true() {
  i=0
  until eval "$1"; do
    i=$((i + 1)); [ "$i" -gt 100 ] && fail "waited for: $2"
    sleep 0.1
  done
}
i=0
until xprop -root >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -gt 100 ] && fail 'Xvfb did not start'; sleep 0.1; done
# What NIRUWM publishes: the session supports studio mode, which is off.
xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO off

plug 0
"$BIN" session --quiet --no-sleep-lock --only studio > "$T/daemon.log" 2>&1 & DAEMON=$!
until_true '[ -d "$XDG_RUNTIME_DIR/niruwm" ] && ls "$XDG_RUNTIME_DIR/niruwm" | grep -q "^studio-"' 'the daemon to start'
"$BIN" session status | grep -q 'studio: studio mode off' || fail "status: $("$BIN" session status)"
pw_top_running && fail 'pw-top runs while studio mode is off'
echo 'PASS: nothing runs while studio mode is off'

"$BIN" studio on > "$T/on.out" || fail "studio on: $(cat "$T/on.out")"
grep -q 'performance once the charger is plugged in' "$T/on.out" || fail "on battery: $(cat "$T/on.out")"
[ "$(active)" = balanced ] || fail "on battery the profile became $(active)"
[ "$(notices 'Studio mode: plug in the charger')" = 1 ] || fail 'no single charger notice'
grep 'plug in the charger' "$T/notices" | grep -q 'switches to performance' || fail 'the charger notice does not say what happens'
echo 'PASS: on battery the profile stays and one notice asks for the charger'

until_true pw_top_running 'pw-top to start with studio mode'
until_true '"$BIN" session status | grep -q "watching xruns"' 'the status to say it watches xruns'
plug 1
until_true '[ "$(active)" = performance ]' 'performance once plugged in'
until_true '[ "$(notices "Studio mode: power profile performance (was balanced)")" = 1 ]' 'the plugged-in notice'
"$BIN" studio status | grep -q 'power profile: performance (was balanced)' || fail "status: $("$BIN" studio status)"
"$BIN" studio status | grep -q 'once the charger is plugged in' && fail 'the battery note stayed'
echo 'PASS: plugged in while on, performance comes, and is recorded for off'

# Xruns: the baseline of 40 does not count; 4 within 30 s do. The warning
# is the root property _NIRUWM_XRUNS (NIRUBAR's xruns module), never a
# notification.
warning() { "$BIN" studio xruns | sed -n 1p; }
sleep 0.5
for n in 41 42 43; do printf '%s\n' "$n" > "$T/err"; sleep 0.5; done
[ "$(warning)" = 'no xrun warning' ] || fail "three xruns made a warning: $(warning)"
printf '44\n' > "$T/err"
until_true '[ "$(warning)" = "Audio dropouts: 4 xruns in 30 s" ]' 'the xrun warning'
"$BIN" studio xruns > "$T/xruns"
grep -q '^alsa_output.usb-Focusrite_Scarlett_4i4 runs a buffer of 256 frames at 48000 Hz (5.3 ms)' "$T/xruns" || fail "no buffer in the advice: $(cat "$T/xruns")"
grep -q 'Try a larger buffer, 512 frames: \[studio\] pipewire_quantum = 512' "$T/xruns" || fail 'no advice'
xprop -root _NIRUWM_XRUNS | grep -q 'Audio dropouts: 4 xruns' || fail 'not on the root window'
[ "$(notices 'Audio dropouts')" = 0 ] || fail 'the xruns made a notification'
# A later burst updates the one warning.
printf '50\n' > "$T/err"
until_true '[ "$(warning)" = "Audio dropouts: 10 xruns in 30 s" ]' 'the updated count'
echo 'PASS: repeated xruns make one warning on the root with buffer advice, updated by later bursts'

# Dismissed: gone, and only xruns from now on count.
[ "$("$BIN" studio xruns dismiss)" = 'xrun warning dismissed' ] || fail 'dismiss'
[ "$(warning)" = 'no xrun warning' ] || fail "dismiss left $(warning)"
sleep 0.6
printf '51\n' > "$T/err"; sleep 1
[ "$(warning)" = 'no xrun warning' ] || fail "one xrun after dismiss brought back $(warning)"
printf '55\n' > "$T/err"
until_true '[ "$(warning)" = "Audio dropouts: 5 xruns in 30 s" ]' 'a new warning after dismiss'
[ "$(notices 'Audio dropouts')" = 0 ] || fail 'a notification after all'
echo 'PASS: dismiss removes it; a new burst shows it again'

"$BIN" studio off > "$T/off.out"
[ "$(active)" = balanced ] || fail "studio off left $(active): $(cat "$T/off.out")"
until_true '! pw_top_running' 'pw-top to end with studio mode'
until_true '[ "$(warning)" = "no xrun warning" ]' 'the warning to end with studio mode'
until_true '"$BIN" session status | grep -q "studio: studio mode off"' 'the status to say off'
echo 'PASS: studio off puts the profile back and ends pw-top'

# On AC from the start: performance at once, no charger notice.
"$BIN" studio on > /dev/null
[ "$(active)" = performance ] || fail "on AC studio on gave $(active)"
[ "$(notices 'plug in the charger')" = 1 ] || fail 'a charger notice on AC'
"$BIN" studio off > /dev/null
[ "$(active)" = balanced ] || fail "off gave $(active)"
# battery_notice = false: no notice on battery.
plug 0
sed -i 's/^auto_enable = false$/auto_enable = false\nbattery_notice = false/' "$XDG_CONFIG_HOME/niruwm/config.toml"
"$BIN" studio on > /dev/null
[ "$(notices 'plug in the charger')" = 1 ] || fail 'battery_notice = false still asked'
"$BIN" studio off > /dev/null
echo 'PASS: on AC at once; battery_notice = false keeps it quiet'
kill "$DAEMON"; wait "$DAEMON" 2>/dev/null || :; DAEMON=""
pw_top_running && fail 'pw-top outlived the daemon'
echo "studio power and xruns PASS"
