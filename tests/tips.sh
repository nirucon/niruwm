#!/bin/sh
# niructl tip (NIRUWM 0.51): the tips catalogue with the user's own keys,
# the daily limit, the quiet moments (Do Not Disturb, a busy desktop mode, a
# locked screen) and on/off. A private Xvfb stands in for the session; a
# fake notify-send records what would be shown. Nothing reaches a real
# notification daemon.
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: tips.sh /absolute/path/to/niructl}
T=$(mktemp -d)
XVFB=""
cleanup() { [ -z "$XVFB" ] || kill "$XVFB" 2>/dev/null || :; rm -rf "$T"; }
trap cleanup EXIT INT TERM
fail() { printf 'FAIL: %s\n' "$1" >&2; exit 1; }
export HOME=$T/home XDG_CONFIG_HOME=$T/home/.config XDG_STATE_HOME=$T/state \
  XDG_DATA_HOME=$T/data NIRUX_MANUAL=$T/data/nirux/current/manual LOG=$T/sent
mkdir -p "$XDG_CONFIG_HOME/niruwm" "$NIRUX_MANUAL" "$T/bin"
printf 'schema 1\nsuite 0.15.33\n' > "$T/data/nirux/current/manifest"
cat > "$NIRUX_MANUAL/tips.toml" <<'TOML'
[[tip]]
id = "reopen-closed"
since = "0.15.29"
title = "Reopen a closed window"
text = "{key:reopen_closed} brings it back."
manual = "02-windows-and-layouts.md#reopen-a-closed-window-supershiftt"

[[tip]]
id = "styles"
since = "0.15.31"
title = "Workspace styles"
text = "{cmd:niructl bar workspaces style retro} switches the style."
manual = "04-bar-and-quick-settings.md#choose-which-workspaces-show-and-their-style"
used = ["config:niruwm:bar.workspaces.style!=numbers"]
TOML
cat > "$T/bin/notify-send" <<'SH'
#!/bin/sh
printf '%s\n' "$*" >> "$LOG"
SH
chmod 755 "$T/bin/notify-send"
export PATH="$T/bin:$PATH"
sent() { [ -f "$LOG" ] && wc -l < "$LOG" | tr -d ' ' || echo 0; }

# The list: the catalogue first, then a tip per uncovered default key.
"$BIN" tip --list > "$T/list"
head -n 1 "$T/list" | grep -q '^reopen-closed .*Super+Shift+T brings it back' || { cat "$T/list"; fail 'first tip with the default key'; }
grep -q '^key-overview .*Press Super+E\.' "$T/list" || fail 'no generated key tip for the overview'
if grep -q '^key-reopen_closed ' "$T/list"; then fail 'a covered key got a tip of its own'; fi
if grep -q '^key-tag-' "$T/list"; then fail 'a numbered family got tips'; fi

# Rebound: the user's key shows; unbound entirely: the tip is left out.
printf '[[keys]]\nkeys = "super+F9"\naction = "reopen_closed"\n[[keys]]\nkeys = "super+shift+t"\naction = "unbind"\n' \
  > "$XDG_CONFIG_HOME/niruwm/config.toml"
"$BIN" tip --list | grep -q '^reopen-closed .*Super+F9 brings it back' || fail 'rebound key not shown'
printf '[[keys]]\nkeys = "super+shift+t"\naction = "unbind"\n' > "$XDG_CONFIG_HOME/niruwm/config.toml"
"$BIN" tip --list | grep -q '^reopen-closed  *no key ' || fail 'unbound key not marked'
# In use: a style other than numbers.
printf '[bar.workspaces]\nstyle = "retro"\n' > "$XDG_CONFIG_HOME/niruwm/config.toml"
"$BIN" tip --list | grep -q '^styles  *in use ' || fail 'used feature not marked'
: > "$XDG_CONFIG_HOME/niruwm/config.toml"

# Without a display --auto defers (nothing sent, not marked).
env -u DISPLAY "$BIN" tip --auto
[ "$(sent)" = 0 ] || fail '--auto sent without a session'

Xvfb :84 -screen 0 1024x768x24 -nolisten tcp -noreset > "$T/xvfb.log" 2>&1 &
XVFB=$!
i=0
while [ ! -S /tmp/.X11-unix/X84 ]; do
  i=$((i + 1)); [ "$i" -lt 100 ] || { cat "$T/xvfb.log"; fail 'Xvfb did not start'; }
  sleep 0.05
done
export DISPLAY=:84

# Do Not Disturb (this boot) defers.
mkdir -p "$XDG_STATE_HOME/nirunotify"
printf 'level=on\nheld=0\nboot=%s\n' "$(cat /proc/sys/kernel/random/boot_id)" > "$XDG_STATE_HOME/nirunotify/dnd"
"$BIN" tip --auto --verbose | grep -q 'deferred: Do Not Disturb' || fail 'DND did not defer'
[ "$(sent)" = 0 ] || fail 'sent during DND'
# A busy desktop mode (meeting) defers.
printf 'level=off\nheld=0\n' > "$XDG_STATE_HOME/nirunotify/dnd"
xprop -root -f _NIRUWM_STATE 8u -set _NIRUWM_STATE '{"mode":{"active":"meeting","source":"auto"}}'
"$BIN" tip --auto --verbose | grep -q 'deferred: the desktop is in meeting mode' || fail 'meeting did not defer'
[ "$(sent)" = 0 ] || fail 'sent during a meeting'
# The default mode: one tip, once a day.
xprop -root -f _NIRUWM_STATE 8u -set _NIRUWM_STATE '{"mode":{"active":"default","source":"manual"}}'
"$BIN" tip --auto
[ "$(sent)" = 1 ] || fail "--auto sent $(sent) tips"
grep -q -- '-u low -c x-nirux.tip' "$LOG" || fail 'not a low tip notification'
grep -q 'x-nirux-open:nirux manual 02-windows-and-layouts.md#reopen-a-closed-window-supershiftt' "$LOG" || fail 'Show more'
grep -q 'x-nirux-open-2:niructl tip next' "$LOG" && grep -q 'x-nirux-open-3:niructl tip off' "$LOG" || fail 'actions'
grep -q 'Tip: Reopen a closed window' "$LOG" || fail 'title'
"$BIN" tip --auto
[ "$(sent)" = 1 ] || fail 'a second tip the same day'
grep -q '^shown=reopen-closed$' "$XDG_STATE_HOME/nirux/tips" || fail 'state'
# Asked for: the next one now, no repeat.
"$BIN" tip next
[ "$(sent)" = 2 ] && tail -n 1 "$LOG" | grep -q 'Tip: Workspace styles' || fail 'tip next'
# Off: --auto stays quiet even when due.
"$BIN" tip off > /dev/null
grep -q '^enabled = false' "$XDG_CONFIG_HOME/nirux/tips.toml" || fail 'tip off did not write the setting'
head -n 1 "$XDG_CONFIG_HOME/nirux/tips.toml" | grep -q '^# NIRUX tips' || fail 'the comment is not on top'
sed -i 's/^last_day=.*/last_day=1/' "$XDG_STATE_HOME/nirux/tips"
before=$(sent)
"$BIN" tip --auto
[ "$(sent)" = "$before" ] || fail 'sent while off'
"$BIN" tip on > /dev/null
"$BIN" tip status | grep -q '^tips: on$' || fail 'status after on'
"$BIN" tip --auto
[ "$(sent)" = $((before + 1)) ] || fail 'not sent once on and due'
printf 'tips: ok\n'
