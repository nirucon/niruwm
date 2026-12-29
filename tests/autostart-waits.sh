#!/bin/sh
# Autostart and recipes wait after each app by its kind (end to end in a
# private X server): NIRUWM runs and `niructl autostart` (what the session
# script runs at login) starts the list. Stand-in
# programs named like a terminal, a browser and Discord record when they
# started and open a small xterm with that class.
#
# - a terminal waits 1 s after its window before the next app, a browser 2 s
#   and Discord 3 s (the last of a group: the longer of that and
#   settle_seconds before the next group);
# - an app without a class keeps the 250 ms spacing (other kind: no wait);
# - `wait_after_ms = 0` on an app takes its wait away;
# - a recipe uses the same waits, and a workspace switch by the user during
#   a long wait stops the sequence at once: the rest of the group starts
#   without waiting, later groups do not start.
#
# Usage: tests/autostart-waits.sh BINDIR   (DISPLAY must be a private X server)
# Needs: xterm, xprop. Takes about 30 seconds.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=$(CDPATH='' cd -- "${1:?usage: autostart-waits.sh BINDIR}" && pwd)
[ -n "${DISPLAY:-}" ] || { printf 'autostart-waits: not-run (no DISPLAY)\n'; exit 0; }
case "$DISPLAY" in :0|:0.0) printf 'autostart-waits: refusing to run on :0\n' >&2; exit 2 ;; esac
command -v xterm >/dev/null 2>&1 || { printf 'autostart-waits: not-run (no xterm)\n'; exit 0; }

T=$(mktemp -d "${TMPDIR:-/tmp}/niruwm-waits.XXXXXX")
WM=
cleanup() {
    [ -z "$WM" ] || kill "$WM" 2>/dev/null || :
    pkill -f "$T" 2>/dev/null || :
    rm -rf "$T"
}
trap cleanup EXIT HUP INT TERM
mkdir -p "$T/bin" "$T/home/.config/niruwm" "$T/state" "$T/data" "$T/run"
chmod 700 "$T/run"
LOG=$T/starts.log
: > "$LOG"
REAL_XTERM=$(command -v xterm)
# A stand-in: records its name and the time (ms), then opens a window with
# its name as class; NAME ending in -nowin opens none.
for name in kitty helium discord nirushare kitty2 helium2 other; do
    cat > "$T/bin/$name" <<EOF
#!/bin/sh
echo "$name \$(date +%s%3N)" >> "$LOG"
case "$name" in
  nirushare) exec sleep 1000 ;;
esac
exec "$REAL_XTERM" -class "$name" -geometry 20x2 -e sleep 1000
EOF
done
chmod 755 "$T/bin"/*

export PATH="$T/bin:$BIN:/usr/local/bin:/usr/bin:/bin" NIRUCTL_NO_NOTICES=1 HOME="$T/home" \
    XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/state" XDG_DATA_HOME="$T/data" \
    XDG_RUNTIME_DIR="$T/run"
# kitty2, helium2 and other are of the other kind (no wait): their names
# are in no list. kitty, helium and discord are found by their names.
cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<'CFG'
terminal = ["true"]
launcher = ["true"]
[bar]
enabled = false
[nightlight]
mode = "manual"
latitude = 59.33
longitude = 18.07
[studio]
auto_enable = false
[autostart]
enabled = true
settle_seconds = 1
return_workspace = 1
[[autostart.apps]]
workspace = 1
class = "kitty"
command = ["kitty"]
[[autostart.apps]]
workspace = 1
class = "helium"
command = ["helium"]
[[autostart.apps]]
workspace = 2
command = ["nirushare"]
[[autostart.apps]]
workspace = 2
class = "discord"
command = ["discord"]
[[autostart.apps]]
workspace = 3
class = "kitty2"
command = ["kitty2"]
wait_after_ms = 0
[[autostart.apps]]
workspace = 3
class = "other"
command = ["other"]

[[recipes]]
name = "Waits"
[[recipes.apps]]
workspace = 4
class = "helium2"
command = ["helium2"]
wait_after_ms = 8000
[[recipes.apps]]
workspace = 4
command = ["nirushare"]
[[recipes.apps]]
workspace = 5
class = "kitty"
command = ["kitty"]
CFG

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    printf -- '--- starts ---\n' >&2; cat "$LOG" >&2
    printf -- '--- niruwm ---\n' >&2; tail -n 30 "$T/wm.log" >&2 2>/dev/null || :
    exit 1
}
ok() { printf 'OK   %s\n' "$*"; }
at() { awk -v n="$1" '$1 == n { print $2; exit }' "$LOG"; }
wait_start() { # NAME SECONDS
    i=0
    until [ -n "$(at "$1")" ]; do
        i=$((i + 1)); [ "$i" -le $(($2 * 10)) ] || fail "$1 did not start within $2 s"
        sleep 0.1
    done
}
# Milliseconds from A's start to B's, within [MIN, MAX].
gap() { # A B MIN MAX WHAT
    d=$(( $(at "$2") - $(at "$1") ))
    [ "$d" -ge "$3" ] && [ "$d" -le "$4" ] || fail "$5: $1 -> $2 took $d ms, expected $3..$4"
    ok "$5: $1 -> $2 after $d ms"
}

"$BIN/niruwm" >>"$T/wm.log" 2>&1 &
WM=$!
i=0
until xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q 'window id'; do
    i=$((i + 1)); [ "$i" -le 100 ] || fail "niruwm did not start"
    sleep 0.1
done
niructl autostart >>"$T/autostart.log" 2>&1
wait_start other 5
# A window maps within about half a second here; each gap is its kind's
# wait plus that.
gap kitty helium 1000 2200 "terminal waits 1 s"
gap helium nirushare 2000 3300 "browser waits 2 s (longer than settle 1 s)"
gap nirushare discord 200 900 "no class, other kind: 250 ms as before"
gap discord kitty2 3000 4300 "Discord waits 3 s"
gap kitty2 other 0 900 "wait_after_ms = 0"

# The recipe: a long wait, then the user switches workspace.
: > "$LOG"
niructl recipe run Waits >>"$T/recipe.log" 2>&1 &
wait_start helium2 10
sleep 1.5
moved=$(date +%s%3N)
niructl tag 7
wait_start nirushare 3
d=$(( $(at nirushare) - moved ))
[ "$d" -le 700 ] || fail "the rest of the group waited $d ms after the user moved"
ok "a workspace switch ends the 8 s wait: the next app $d ms later"
sleep 3
[ -z "$(at kitty)" ] || fail "the next group started after the user moved"
ok "later groups do not start after the user moved"
echo "PASS autostart waits"
