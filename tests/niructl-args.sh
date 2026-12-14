#!/bin/sh
# niructl never panics on missing arguments, and `niructl dnd` alone prints
# the Do Not Disturb status. Every niructl process has a private PATH, HOME
# and runtime dir and no display, so nothing real is asked or changed.
set -eu
BIN=${1:?usage: niructl-args.sh /absolute/path/to/niructl}
BIN=$(CDPATH='' cd -- "$(dirname "$BIN")" && pwd)/$(basename "$BIN")
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/empty" "$T/home" "$T/run"
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
run() {
  env -i HOME="$T/home" XDG_RUNTIME_DIR="$T/run" XDG_CONFIG_HOME="$T/home/.config" \
    XDG_STATE_HOME="$T/home/.local/state" NIRU_CALLS="$T/calls" PATH="$P" "$BIN" "$@"
}

# A fake NIRUNOTIFY that records its arguments and answers like the real one.
cat > "$T/bin/nirunotify" <<'STUB'
#!/bin/sh
printf '%s\n' "$*" >> "$NIRU_CALLS"
[ "$*" = '--dnd status' ] && echo 'dnd off'
exit 0
STUB
chmod +x "$T/bin/nirunotify"

P=$T/bin
: > "$T/calls"
out=$(run dnd 2>"$T/err") || fail "niructl dnd failed: $(cat "$T/err")"
[ "$out" = 'dnd off' ] || fail "niructl dnd printed: $out"
grep -qxF -- '--dnd status' "$T/calls" || fail "niructl dnd asked: $(cat "$T/calls")"
grep -q panicked "$T/err" && fail "niructl dnd panicked: $(cat "$T/err")"

: > "$T/calls"
out=$(run dnd status) || fail 'niructl dnd status failed'
[ "$out" = 'dnd off' ] || fail "niructl dnd status printed: $out"

# With no notifier at all it is a plain error, not a panic.
P=$T/empty
code=0
run dnd >/dev/null 2>"$T/err" || code=$?
[ "$code" -ne 0 ] && [ "$code" -ne 101 ] || fail "dnd without a notifier exited $code"
grep -q panicked "$T/err" && fail "dnd without a notifier panicked"

# Read-only commands without their arguments: an answer or an error, never a panic.
for cmd in dnd audio bluetooth display powerprofile mode config "do"; do
  code=0
  run "$cmd" >/dev/null 2>"$T/err" </dev/null || code=$?
  [ "$code" -ne 101 ] || fail "niructl $cmd panicked: $(cat "$T/err")"
  if grep -q panicked "$T/err"; then fail "niructl $cmd panicked: $(cat "$T/err")"; fi
done
echo 'niructl-args: ok'
