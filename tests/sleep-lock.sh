#!/bin/sh
# Lock before suspend through `niructl session`: a logind delay inhibitor
# is held; on PrepareForSleep(true) the session snapshots the autostart
# programs, locks, and closes the inhibitor only after the lock is ready
# (or reports a failed lock loudly); after PrepareForSleep(false) it holds a
# new inhibitor.
#
# Usage: sh tests/sleep-lock.sh /absolute/path/to/niructl
#
# Runs against a stand-in logind (tests/fake-logind.py, python3-gi) on a
# private bus given as the system bus. No display is needed; nothing of the
# real system is touched.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: sleep-lock.sh /absolute/path/to/niructl}
SRC=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
if ! python3 -c 'from gi.repository import Gio' 2>/dev/null; then
  echo 'sleep-lock: not-run (python3-gi absent)'; exit 0
fi
command -v dbus-daemon >/dev/null 2>&1 || { echo 'sleep-lock: not-run (no dbus-daemon)'; exit 0; }
T=$(mktemp -d)
BUS_PID=""; LOGIND=""; DAEMON=""
cleanup() {
  [ -z "$DAEMON" ] || kill "$DAEMON" 2>/dev/null || :
  [ -z "$LOGIND" ] || kill "$LOGIND" 2>/dev/null || :
  [ -z "$BUS_PID" ] || kill "$BUS_PID" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL $*"; echo '--- daemon log'; cat "$T/daemon.log" 2>/dev/null || :; echo '--- logind'; cat "$T/logind.out" 2>/dev/null || :; echo '--- calls'; cat "$T/calls" 2>/dev/null || :; exit 1; }

mkdir -p "$T/bin" "$T/home" "$T/run"
chmod 700 "$T/run"
: > "$T/calls"
# The daemon runs niructl from PATH for the lock and the snapshot, as the
# shell pipeline did; this wrapper records those and runs the rest.
cat > "$T/bin/niructl" <<EOF
#!/bin/sh
case "\$1" in
  lock) echo "lock \$*" >> "$T/calls"; sleep 1; [ ! -e "$T/lock-fails" ] || exit 1; echo "lock ready" >> "$T/calls"; exit 0 ;;
  autostart) echo "snapshot \$*" >> "$T/calls"; exit 0 ;;
esac
exec "$BIN" "\$@"
EOF
printf '#!/bin/sh\nexit 0\n' > "$T/bin/nirulock"
printf '#!/bin/sh\necho "notify $*" >> "%s/calls"\n' "$T" > "$T/bin/notify-send"
chmod 755 "$T/bin/"*

# A private session bus that stays in this test's process group (--fork
# would leave it): ADDRESS and PID, one per line, in FILE.
private_bus() { # HOME FILE
  : > "$2"
  env -i HOME="$1" PATH=/usr/bin:/bin dbus-daemon --session --nofork --print-address=1 --print-pid=1 > "$2" 2>/dev/null &
  pb_i=0
  until [ "$(wc -l < "$2")" -ge 2 ]; do
    pb_i=$((pb_i + 1)); [ "$pb_i" -le 200 ] || return 1
    sleep 0.025
  done
}
private_bus "$T/home" "$T/bus.info" || fail 'cannot start a private D-Bus bus'
BUS_INFO=$(cat "$T/bus.info")
BUS=$(printf '%s\n' "$BUS_INFO" | sed -n 1p)
BUS_PID=$(printf '%s\n' "$BUS_INFO" | sed -n 2p)
mkfifo "$T/logind.in"
DBUS_SYSTEM_BUS_ADDRESS=$BUS python3 "$SRC/fake-logind.py" < "$T/logind.in" > "$T/logind.out" 2>&1 &
LOGIND=$!
exec 9> "$T/logind.in"
i=0
until grep -q '^ready' "$T/logind.out"; do
  i=$((i + 1)); [ "$i" -gt 100 ] && fail 'the stand-in logind did not start'
  sleep 0.1
done

env -i HOME="$T/home" PATH="$T/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" \
  XDG_STATE_HOME="$T/home/.local/state" XDG_CONFIG_HOME="$T/home/.config" \
  DBUS_SYSTEM_BUS_ADDRESS="$BUS" "$T/bin/niructl" session --only sleep-lock > "$T/daemon.log" 2>&1 &
DAEMON=$!
wait_for() {
  i=0
  until grep -q "$1" "$2"; do
    i=$((i + 1)); [ "$i" -gt 100 ] && fail "waited for $1 in $2"
    sleep 0.1
  done
}
wait_for '^inhibit sleep|NIRU|Lock before suspend|delay$' "$T/logind.out"
echo 'PASS: a delay inhibitor (sleep, NIRU, Lock before suspend) is held'

echo sleep >&9
wait_for '^released' "$T/logind.out"
ms=$(sed -n 's/^released //p' "$T/logind.out" | head -n1)
[ "$ms" != never ] || fail 'the inhibitor was never released'
[ "$ms" -ge 900 ] || fail "the inhibitor was released after ${ms} ms, before the lock was ready"
grep -q '^snapshot autostart snapshot' "$T/calls" || fail 'no autostart snapshot before the sleep'
grep -q '^lock lock --reason suspend' "$T/calls" || fail 'no lock with reason suspend'
grep -q '^lock ready' "$T/calls" || fail 'the lock did not finish'
echo "PASS: the inhibitor is released only after the lock is ready (${ms} ms)"

i=0
until [ "$(grep -c '^inhibit' "$T/logind.out")" -ge 2 ]; do
  i=$((i + 1)); [ "$i" -gt 100 ] && fail 'no new inhibitor after the wake-up'
  sleep 0.1
done
echo 'PASS: a new inhibitor is held after the wake-up'

# elogind answers PrepareForSleep(false) before it ends the sleep and
# refuses sleep inhibitors for a moment (seen on Void in a VM, tests/vm-sleep):
# the daemon asks again on the same connection, well before its 5 s
# reconnect, and says nothing about logind being unavailable.
echo 'sleep-elogind 1500' >&9
i=0
until [ "$(grep -c '^released' "$T/logind.out")" -ge 2 ]; do
  i=$((i + 1)); [ "$i" -gt 100 ] && fail 'the inhibitor was not released (elogind case)'
  sleep 0.1
done
i=0
until [ "$(grep -c '^inhibit' "$T/logind.out")" -ge 3 ]; do
  i=$((i + 1)); [ "$i" -gt 35 ] && fail 'no new inhibitor within 3.5 s while elogind refused it for 1.5 s'
  sleep 0.1
done
grep -q '^refused' "$T/logind.out" || fail 'the stand-in logind never refused (test broken)'
! grep -q 'provider unavailable' "$T/daemon.log" || fail 'a refused inhibitor after the wake was reported as logind unavailable'
echo "PASS: elogind's refusal right after the wake: the inhibitor is held again after $((i * 100)) ms"

: > "$T/lock-fails"
echo sleep >&9
i=0
until [ "$(grep -c '^released' "$T/logind.out")" -ge 3 ]; do
  i=$((i + 1)); [ "$i" -gt 150 ] && fail 'the inhibitor was not released after a failed lock'
  sleep 0.1
done
grep -q '^notify .*critical Lock before suspend failed' "$T/calls" || fail 'a failed lock was not reported'
grep -q 'lock failed; external suspend delay is finite' "$T/daemon.log" || fail 'a failed lock was not logged'
echo 'PASS: a failed lock is reported loudly and the sleep is not held up'
"$T/bin/niructl" session status >/dev/null 2>&1 || :
echo 'PASS: lock before suspend through niructl session'
