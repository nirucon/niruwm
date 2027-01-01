#!/bin/sh
# 0.60 rate: a program holding studio mode's buffer with its project's
# rate (NIRUX_BUFFER_RATE, NIRUDAW 1.17) gets PipeWire's rate forced to it,
# and the rate comes back when it lets go, dies, or studio mode turns off.
# Usage: sh tests/studio-rate.sh /absolute/path/to/niructl
# Runs a private Xvfb (STUDIO_TEST_DISPLAY, default :94) and a stand-in
# pw-metadata that keeps the settings in a file. Needs Xvfb and xprop.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: studio-rate.sh /absolute/path/to/niructl}
D=${STUDIO_TEST_DISPLAY:-:94}
command -v Xvfb >/dev/null 2>&1 && command -v xprop >/dev/null 2>&1 \
  || { echo 'studio-rate: not-run (Xvfb or xprop absent)'; exit 0; }
T=$(mktemp -d)
XPID=""; DAEMON=""; HOLDER=""
cleanup() {
  [ -z "$HOLDER" ] || kill "$HOLDER" 2>/dev/null || :
  [ -z "$DAEMON" ] || kill "$DAEMON" 2>/dev/null || :
  [ -z "$XPID" ] || kill "$XPID" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL $*"; echo '--- daemon log'; cat "$T/daemon.log" 2>/dev/null || :; echo '--- pw'; cat "$T/pw" 2>/dev/null || :; exit 1; }

Xvfb "$D" -screen 0 1024x768x24 -nolisten tcp -noreset >/dev/null 2>&1 & XPID=$!
export DISPLAY=$D HOME=$T/home XDG_RUNTIME_DIR=$T/run XDG_CONFIG_HOME=$T/config XDG_STATE_HOME=$T/state
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/niruwm" "$T/bin"
chmod 700 "$XDG_RUNTIME_DIR"
cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<'EOF'
[studio]
dnd = false
compositor = false
power_profile = ""
xrun_watch = false
auto_enable = false
pipewire_quantum = 128
pipewire_quantum_play = 256

[battery]
auto_profile = false
frugal = false
EOF
# pw-metadata -n settings [0 KEY VALUE]: the settings in a file.
printf "clock.rate 44100\nclock.force-quantum 0\nclock.force-rate 0\n" > "$T/pw"
cat > "$T/bin/pw-metadata" <<EOF
#!/bin/sh
F="$T/pw"
if [ "\$#" -ge 5 ]; then
  grep -v "^\$4 " "\$F" > "\$F.new" || :
  printf '%s %s\n' "\$4" "\$5" >> "\$F.new"
  mv "\$F.new" "\$F"
  exit 0
fi
while read -r k v; do
  printf "update: id:0 key:'%s' value:'%s' type:''\n" "\$k" "\$v"
done < "\$F"
EOF
chmod +x "$T/bin/"*
export PATH="$T/bin:$PATH"
forced() { sed -n 's/^clock.force-quantum //p' "$T/pw"; }
until_true() {
  i=0
  until eval "$1"; do
    i=$((i + 1)); [ "$i" -gt 150 ] && fail "waited for: $2"
    sleep 0.1
  done
}
i=0
until xprop -root >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -gt 100 ] && fail 'Xvfb did not start'; sleep 0.1; done
xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO off

"$BIN" session --quiet --no-sleep-lock --only studio > "$T/daemon.log" 2>&1 & DAEMON=$!
until_true '[ -d "$XDG_RUNTIME_DIR/niruwm" ] && ls "$XDG_RUNTIME_DIR/niruwm" | grep -q "^studio-"' 'the daemon to start'
"$BIN" studio on > "$T/on.out" 2>&1 || fail "studio on: $(cat "$T/on.out")"
rate() { sed -n 's/^clock.force-rate //p' "$T/pw"; }
[ "$(forced)" = 128 ] || fail "studio on forced $(forced), not 128"
# fixaudio restarted PipeWire: its settings start empty. `studio reapply`
# forces the buffer again at once.
sed -i 's/^clock.force-quantum .*/clock.force-quantum 0/' "$T/pw"
"$BIN" studio reapply > "$T/re.out" 2>&1 || fail "reapply: $(cat "$T/re.out")"
[ "$(forced)" = 128 ] || fail "reapply forced $(forced), not 128: $(cat "$T/re.out")"
"$BIN" studio reapply > "$T/re2.out" 2>&1 || fail "second reapply: $(cat "$T/re2.out")"
[ "$(forced)" = 128 ] || fail "a second reapply changed the buffer to $(forced)"
echo 'PASS: studio reapply forces the buffer again after a PipeWire restart'

# A player left the graph at 44.1 kHz. NIRUDAW holds the buffer with its
# project's rate: PipeWire's rate is forced to it.
sleep 600 & HOLDER=$!
NIRUX_BUFFER_PID=$HOLDER NIRUX_BUFFER_RATE=48000 "$BIN" studio buffer play --by nirudaw > "$T/a.out" 2>&1 \
  || fail "the hold: $(cat "$T/a.out")"
[ "$(rate)" = 48000 ] || fail "the rate is $(rate), not 48000: $(cat "$T/a.out")"
grep -q "48000 Hz for NIRUDAW's project" "$T/a.out" || fail "no rate line: $(cat "$T/a.out")"
"$BIN" studio status > "$T/s.out" 2>&1 || :
grep -q "PipeWire rate: 48000 Hz for NIRUDAW's project (was PipeWire's own)" "$T/s.out" || fail "status: $(cat "$T/s.out")"
# Asking again (another size) keeps the rate from before the first hold.
NIRUX_BUFFER_PID=$HOLDER NIRUX_BUFFER_RATE=48000 "$BIN" studio buffer record --by nirudaw > "$T/b.out" 2>&1 \
  || fail "the second ask: $(cat "$T/b.out")"
grep -q "(was PipeWire's own)" "$T/b.out" || fail "the rate before was lost: $(cat "$T/b.out")"
echo 'PASS: a holder gets its project rate'

# It lets go: PipeWire's own rate again.
"$BIN" studio buffer release --by nirudaw > "$T/c.out" 2>&1 || fail "release: $(cat "$T/c.out")"
[ "$(rate)" = 0 ] || fail "release left the rate at $(rate)"
echo 'PASS: letting go gives the rate back'

# A program that asks without a rate (REAPER by hand, an older NIRUDAW)
# leaves the rate alone.
NIRUX_BUFFER_PID=$HOLDER "$BIN" studio buffer play --by reaper > "$T/d.out" 2>&1 || fail "reaper: $(cat "$T/d.out")"
[ "$(rate)" = 0 ] || fail "a request without a rate set $(rate)"
"$BIN" studio buffer release --by reaper > /dev/null 2>&1 || :
# REAPER with a rate (reaper-suite names it) gets it too.
NIRUX_BUFFER_PID=$HOLDER NIRUX_BUFFER_RATE=44100 "$BIN" studio buffer play --by reaper > "$T/e.out" 2>&1 || fail "reaper rate: $(cat "$T/e.out")"
[ "$(rate)" = 44100 ] || fail "REAPER's rate is $(rate)"
"$BIN" studio buffer release --by reaper > /dev/null 2>&1 || :
[ "$(rate)" = 0 ] || fail "REAPER's release left $(rate)"
echo 'PASS: only a program that names its rate changes it'

# By hand (REAPER, which cannot ask): --rate holds it until release.
"$BIN" studio buffer record --rate 48000 > "$T/r.out" 2>&1 || fail "by hand: $(cat "$T/r.out")"
[ "$(rate)" = 48000 ] || fail "by hand got $(rate)"
grep -q "chosen by you (by hand)" "$T/r.out" || fail "by-hand words: $(cat "$T/r.out")"
"$BIN" studio buffer release > /dev/null 2>&1 || fail 'by-hand release'
[ "$(rate)" = 0 ] || fail "the by-hand release left $(rate)"
if "$BIN" studio buffer record --rate 12 > "$T/bad.out" 2>&1; then fail 'a bad rate was taken'; fi
echo 'PASS: a rate by hand (REAPER) holds until release'

# The holder dies without letting go: the daemon gives the rate back.
NIRUX_BUFFER_PID=$HOLDER NIRUX_BUFFER_RATE=48000 "$BIN" studio buffer play --by nirudaw > "$T/f.out" 2>&1 \
  || fail "the third hold: $(cat "$T/f.out")"
[ "$(rate)" = 48000 ] || fail "the third hold got $(rate)"
kill "$HOLDER"; wait "$HOLDER" 2>/dev/null || :; HOLDER=""
until_true '[ "$(rate)" = 0 ]' 'the rate to come back after the holder died'
echo 'PASS: a holder that is gone gives the rate back'

# Studio mode turns off while a program holds a rate: it comes back too.
sleep 600 & HOLDER=$!
NIRUX_BUFFER_PID=$HOLDER NIRUX_BUFFER_RATE=96000 "$BIN" studio buffer play --by nirudaw > "$T/g.out" 2>&1 \
  || fail "the fourth hold: $(cat "$T/g.out")"
[ "$(rate)" = 96000 ] || fail "the fourth hold got $(rate)"
"$BIN" studio off > "$T/h.out" 2>&1 || fail "off: $(cat "$T/h.out")"
[ "$(rate)" = 0 ] || fail "studio off left the rate at $(rate): $(cat "$T/h.out")"
[ "$(forced)" = 0 ] || fail "studio off left the buffer at $(forced)"
echo 'PASS: studio off gives the rate back'
echo 'studio-rate: all passed'
