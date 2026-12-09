#!/bin/sh
# NIRU-SESSIOND supervision in session/niruwm-session: a niru-sessiond that
# dies during the session (here SIGSEGV) is started again after 1, then 2 s;
# after the third death within 10 minutes the separate helpers take over, and
# stopping the supervisor (logout) stops whatever runs in its place.
#
# Usage: sh tests/sessiond-supervise.sh NIRU_SESSIOND
#   SUPERVISE_TEST_DISPLAY=:918 chooses the private Xvfb display.
# The supervisor function is taken from the session script itself; the
# separate helpers are stand-ins that only record that they ran.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
SD=$(CDPATH='' cd -- "$(dirname -- "${1:?usage: sessiond-supervise.sh NIRU_SESSIOND}")" && pwd)/${1##*/}
SRC=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
DISP=${SUPERVISE_TEST_DISPLAY:-:918}
T=$(mktemp -d)
XVFB=""
SUP=""
cleanup() {
  [ -z "$SUP" ] || kill "$SUP" 2>/dev/null || :
  [ -z "$XVFB" ] || kill "$XVFB" 2>/dev/null || :
  sleep 0.3
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { printf 'FAIL %s\n--- log\n' "$*" >&2; cat "$T/wm.log" >&2; exit 1; }
ok() { printf 'OK   %s\n' "$*"; }
until_true() { # TENTHS COMMAND...
  ut_n=$1; shift
  while ! "$@"; do
    ut_n=$((ut_n - 1)); [ "$ut_n" -gt 0 ] || return 1
    sleep 0.1
  done
}

export HOME="$T/home" XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/home/.local/state" \
  XDG_RUNTIME_DIR="$T/run" DISPLAY="$DISP"
mkdir -p "$HOME/.config/niruwm" "$XDG_STATE_HOME" "$XDG_RUNTIME_DIR" "$T/bin"
chmod 700 "$XDG_RUNTIME_DIR"
printf '[bar]\nenabled = false\n[wallpaper]\nenabled = false\n' > "$HOME/.config/niruwm/config.toml"
cp "$SD" "$T/bin/niru-sessiond"
for helper in niruclipboard nirugestured niruidle niructl; do
  printf '#!/bin/sh\necho "%s $*" >> "%s/helpers"\nexec sleep 3600\n' "$helper" "$T" > "$T/bin/$helper"
  chmod 755 "$T/bin/$helper"
done
export PATH="$T/bin:/usr/bin:/bin"

Xvfb "$DISP" -screen 0 1024x768x24 -nolisten tcp >/dev/null 2>&1 &
XVFB=$!
until_true 50 xdpyinfo >/dev/null 2>&1 || fail "Xvfb $DISP did not start"

# The functions under test, from the session script itself.
awk '/^supervise_(stop|sessiond)\(\) \{/,/^\}/' "$SRC/session/niruwm-session" > "$T/supervise.sh"
grep -q 'niru-sessiond "\$@"' "$T/supervise.sh" || fail "no supervise_sessiond in the session script"
cat > "$T/run.sh" <<EOF
set -eu
WM_LOG="$T/wm.log"
exec 3>>"\$WM_LOG"
log() { printf '[niruwm] %s\n' "\$*" >&3; }
START_SLEEP_LOCK=1
start_separate_helpers() {
  niruclipboard daemon & CLIPBOARD_PID=\$!
  niruidle & IDLE_PID=\$!
  niructl session --quiet & SESSION_PID=\$!
}
. "$T/supervise.sh"
supervise_sessiond run --without idle,gestures
EOF
sh "$T/run.sh" &
SUP=$!

# Rust's own SIGSEGV handler (stack-overflow detection) takes a SIGSEGV sent
# by kill(2), puts the default action back and returns, since no fault
# happens again. A real crash faults again at once; here a second signal does.
segv() { kill -SEGV "$1"; sleep 0.1; kill -SEGV "$1" 2>/dev/null || :; }
sd_pid() { pgrep -u "$(id -u)" -x niru-sessiond -P "$SUP" 2>/dev/null | head -n 1; }
has_pid() { [ -n "$(sd_pid)" ]; }
answers() { niru-sessiond status >/dev/null 2>&1; }
until_true 50 has_pid || fail "niru-sessiond did not start"
until_true 50 answers || fail "niru-sessiond does not answer status"
ok "niru-sessiond runs under the supervisor"

for round in 1 2; do
  old=$(sd_pid)
  segv "$old"
  new_pid() { p=$(sd_pid); [ -n "$p" ] && [ "$p" != "$old" ]; }
  until_true 80 new_pid || fail "niru-sessiond was not started again after crash $round"
  until_true 50 answers || fail "the new niru-sessiond does not answer after crash $round"
  grep -q "niru-sessiond ended with status 139; starting it again" "$T/wm.log" ||
    fail "the crash was not logged"
  ok "crash $round: started again ($old -> $(sd_pid))"
done
! grep -qE '^(niruclipboard|niruidle|niructl session)' "$T/helpers" 2>/dev/null ||
  fail "separate helpers ran while niru-sessiond worked"

segv "$(sd_pid)"
in_helpers() { [ -s "$T/helpers" ] && grep -q '^niructl session' "$T/helpers"; }
until_true 50 in_helpers || fail "the separate helpers did not take over after the third crash"
grep -q "niru-sessiond died 3 times in 10 minutes" "$T/wm.log" || fail "the fallback was not logged"
sleep 1.5
has_pid && fail "niru-sessiond was started a fourth time"
for h in niruclipboard niruidle 'niructl session'; do
  grep -q "^$h" "$T/helpers" || fail "$h did not start"
done
ok "third crash in 10 minutes: the separate helpers run instead"

children=$(pgrep -P "$SUP" | tr '\n' ' ')
[ -n "$children" ] || fail "the helpers are not children of the supervisor"
kill "$SUP"
gone() { ! kill -0 "$SUP" 2>/dev/null; }
until_true 50 gone || fail "the supervisor did not stop"
SUP=""
sleep 0.3
for p in $children; do
  ! kill -0 "$p" 2>/dev/null || fail "left running after logout: $p ($(cat "/proc/$p/cmdline" 2>/dev/null | tr '\0' ' '))"
done
ok "logout stops the helpers that took over"

# A clean exit of niru-sessiond (the session ends) is not a crash.
cat > "$T/run2.sh" <<EOF
WM_LOG="$T/wm2.log"
exec 3>>"\$WM_LOG"
log() { printf '[niruwm] %s\n' "\$*" >&3; }
start_separate_helpers() { echo started >> "$T/fallback2"; }
. "$T/supervise.sh"
supervise_sessiond --version
EOF
sh "$T/run2.sh" || fail "a clean exit did not end the supervisor cleanly"
[ ! -e "$T/fallback2" ] || fail "a clean exit started something"
ok "a clean exit ends the supervisor without a restart"
printf 'PASS sessiond supervision\n'
