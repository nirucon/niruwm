#!/bin/sh
# 0.59.1: studio mode's buffer held by a program that is gone. A program
# that names its process (NIRUX_BUFFER_PID, NIRUDAW 1.16.2) and then dies
# without letting go (killed, crashed) holds nothing: another program's
# request is no longer refused, and the session daemon gives studio mode
# its own size back within a few seconds. A holder without a process id
# (an older NIRUDAW) keeps today's rule: it holds until it lets go.
#
# Usage: sh tests/studio-buffer-holder.sh /absolute/path/to/niructl
# Runs a private Xvfb (STUDIO_TEST_DISPLAY, default :95) and a stand-in
# pw-metadata that keeps the settings in a file. Needs Xvfb and xprop.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: studio-buffer-holder.sh /absolute/path/to/niructl}
D=${STUDIO_TEST_DISPLAY:-:95}
command -v Xvfb >/dev/null 2>&1 && command -v xprop >/dev/null 2>&1 \
  || { echo 'studio-buffer-holder: not-run (Xvfb or xprop absent)'; exit 0; }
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
printf "clock.rate 48000\nclock.force-quantum 0\n" > "$T/pw"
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
[ "$(forced)" = 128 ] || fail "studio on forced $(forced), not 128"

# A program that names its process holds the play size for a recording.
sleep 600 & HOLDER=$!
NIRUX_BUFFER_PID=$HOLDER "$BIN" studio buffer play --by nirudaw --recording > "$T/a.out" 2>&1 \
  || fail "the hold: $(cat "$T/a.out")"
[ "$(forced)" = 256 ] || fail "the holder got $(forced)"
if "$BIN" studio buffer record --by other > "$T/b.out" 2>&1; then
  fail "another program took a held buffer: $(cat "$T/b.out")"
fi
grep -q 'held' "$T/b.out" || fail "no held answer: $(cat "$T/b.out")"
echo 'PASS: a living holder keeps the buffer'

# It dies without letting go: the daemon gives studio mode its size back.
kill "$HOLDER"; wait "$HOLDER" 2>/dev/null || :; HOLDER=""
until_true '[ "$(forced)" = 128 ]' 'studio mode to get its size back'
until_true 'grep -q "nirudaw (process [0-9]*) is gone" "$T/daemon.log"' 'the log line'
"$BIN" studio buffer > "$T/c.out" 2>&1 || fail "show: $(cat "$T/c.out")"
grep -q 'nirudaw' "$T/c.out" && fail "the gone holder is still named: $(cat "$T/c.out")"
echo 'PASS: a holder that is gone gets no more say, studio mode takes its size back'

# A gone holder never blocks another program's request either (the daemon
# stopped: the request itself looks).
kill "$DAEMON"; wait "$DAEMON" 2>/dev/null || :; DAEMON=""
sleep 600 & HOLDER=$!
NIRUX_BUFFER_PID=$HOLDER "$BIN" studio buffer play --by nirudaw --recording > "$T/d.out" 2>&1 \
  || fail "the second hold: $(cat "$T/d.out")"
kill "$HOLDER"; wait "$HOLDER" 2>/dev/null || :; HOLDER=""
"$BIN" studio buffer record --by other > "$T/e.out" 2>&1 || fail "refused for a gone holder: $(cat "$T/e.out")"
[ "$(forced)" = 128 ] || fail "the other program got $(forced)"
echo 'PASS: a request is not refused for a holder that is gone'

# No process id (an older NIRUDAW): the hold stays until it lets go.
"$BIN" studio buffer play --by nirudaw --recording > "$T/f.out" 2>&1 || fail "the old hold: $(cat "$T/f.out")"
if "$BIN" studio buffer record --by other > "$T/g.out" 2>&1; then
  fail "a hold without a process id was taken: $(cat "$T/g.out")"
fi
"$BIN" studio buffer release --by nirudaw > "$T/h.out" 2>&1 || fail "release: $(cat "$T/h.out")"
[ "$(forced)" = 128 ] || fail "release left $(forced)"
echo 'PASS: a hold without a process id keeps today'"'"'s rule'
"$BIN" studio off > /dev/null 2>&1 || :
echo 'studio-buffer-holder: all passed'
