#!/bin/sh
# Automatic meeting mode (NIRUWM 0.51) end to end in a private X server:
# NIRUWM runs, the test publishes NIRUBAR's PipeWire snapshot
# (`_NIRUBAR_AUDIO`) as the bar's reader would, and fake wpctl,
# powerprofilesctl and nirunotify record what the modes did.
#
# - a call app (Helium) capturing the microphone turns meeting mode on after
#   start_seconds: DND meeting, balanced, screen kept awake, the muted
#   microphone stays muted, `mode status` says auto:call;
# - the call ends: after end_seconds the mode and DND from before come back
#   exactly (DND on, set by hand outside any mode, power-saver);
# - a capture shorter than start_seconds does nothing;
# - REAPER, Ardour and a Wine program capturing never start anything;
# - from strict nothing changes during or after a call;
# - a mode chosen during the call stays after it;
# - from focus, the call's meeting gives focus back;
# - DND turned off by hand during the call stays off afterwards;
# - with [modes.auto_meeting] enabled = false nothing happens.
#
# Usage: tests/auto-meeting.sh BINDIR   (DISPLAY must be a private X server)
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=$(CDPATH='' cd -- "${1:?usage: auto-meeting.sh BINDIR}" && pwd)
[ -n "${DISPLAY:-}" ] || { printf 'auto-meeting: not-run (no DISPLAY)\n'; exit 0; }
case "$DISPLAY" in :0|:0.0) printf 'auto-meeting: refusing to run on :0\n' >&2; exit 2 ;; esac
command -v xprop >/dev/null 2>&1 || { printf 'auto-meeting: not-run (no xprop)\n'; exit 0; }

T=$(mktemp -d "${TMPDIR:-/tmp}/niruwm-meeting.XXXXXX")
WM=
cleanup() {
    [ -z "$WM" ] || kill "$WM" 2>/dev/null || :
    rm -rf "$T"
}
trap cleanup EXIT HUP INT TERM
mkdir -p "$T/bin" "$T/home/.config/niruwm" "$T/state" "$T/run" "$T/s"
chmod 700 "$T/run"
S=$T/s
LOG=$T/calls.log
: > "$LOG"
echo 0.50 > "$S/sink"; echo 0 > "$S/sink_mute"
echo 0.70 > "$S/source"; echo 1 > "$S/source_mute"
echo power-saver > "$S/power"
echo off > "$S/dnd"

cat > "$T/bin/wpctl" <<EOF
#!/bin/sh
echo "wpctl \$*" >> "$LOG"
node=sink; [ "\$2" = "@DEFAULT_AUDIO_SOURCE@" ] && node=source
case "\$1" in
  get-volume) m=""; [ "\$(cat $S/\${node}_mute)" = 1 ] && m=" [MUTED]"; echo "Volume: \$(cat $S/\$node)\$m" ;;
  set-volume) echo "\$3" > "$S/\$node" ;;
  set-mute) echo "\$3" > "$S/\${node}_mute" ;;
  *) exit 1 ;;
esac
EOF
cat > "$T/bin/powerprofilesctl" <<EOF
#!/bin/sh
echo "powerprofilesctl \$*" >> "$LOG"
case "\$1" in
  get) cat "$S/power" ;;
  list) printf '  performance:\n    Driver: fake\n\n  balanced:\n    Driver: fake\n\n  power-saver:\n    Driver: fake\n' ;;
  set) echo "\$2" > "$S/power" ;;
  *) exit 1 ;;
esac
EOF
cat > "$T/bin/nirunotify" <<EOF
#!/bin/sh
echo "nirunotify \$*" >> "$LOG"
[ "\$1" = --dnd ] || exit 0
case "\$2" in
  status) echo "dnd \$(cat $S/dnd)" ;;
  on|off|meeting|hold) echo "\$2" > "$S/dnd"; echo "dnd \$2" ;;
  *) exit 2 ;;
esac
EOF
chmod 755 "$T/bin"/*

export PATH="$T/bin:$BIN:/usr/local/bin:/usr/bin:/bin" NIRUCTL_NO_NOTICES=1 HOME="$T/home" \
    XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run"
CONFIG=$XDG_CONFIG_HOME/niruwm/config.toml
write_config() { # ENABLED
    cat > "$CONFIG" <<CFG
terminal = ["true"]
launcher = ["true"]
[wallpaper]
[bar]
enabled = false
[nightlight]
mode = "manual"
[studio]
auto_enable = false
[modes.auto_meeting]
enabled = $1
start_seconds = 1
end_seconds = 2
CFG
}
write_config true

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    printf -- '--- calls ---\n' >&2; tail -n 40 "$LOG" >&2
    printf -- '--- niruwm ---\n' >&2; tail -n 30 "$T/wm.log" >&2 2>/dev/null || :
    exit 1
}
ok() { printf 'OK   %s\n' "$*"; }
root() { xprop -root "$1" 2>/dev/null | sed -n 's/^[^=]*= //p'; }
ctl() { "$BIN/niructl" "$@" >"$T/out" 2>"$T/err" || fail "niructl $* failed: $(cat "$T/err")"; }
is() { # FILE VALUE WHAT
    [ "$(cat "$S/$1")" = "$2" ] || fail "$3: $1 is $(cat "$S/$1"), expected $2"
}
applied() {
    i=0
    until root _NIRUWM_MODE_SAVED | grep -q "applied=$1\\\\n"; do
        i=$((i + 1)); [ $i -lt 100 ] || fail "mode $1 was not applied (saved: $(root _NIRUWM_MODE_SAVED))"; sleep 0.1
    done
    sleep 0.3
}
active() { # MODE SOURCE
    ctl mode status --json
    grep -q "\"active\":\"$1\"" "$T/out" && grep -q "\"source\":\"$2\"" "$T/out" ||
        fail "mode status is not $1 ($2): $(cat "$T/out")"
}
# What NIRUBAR's reader publishes: one capture per argument, APP:BINARY.
publish() {
    list=
    for c in "$@"; do
        item=$(printf '{"kind":"microphone","app":"%s","binary":"%s"}' "${c%%:*}" "${c#*:}")
        list=${list:+$list,}$item
    done
    xprop -root -f _NIRUBAR_AUDIO 8u -set _NIRUBAR_AUDIO \
        "{\"microphone\":[],\"camera\":[],\"audio_known\":true,\"audio_missing\":false,\"captures\":[${list}]}"
}
no_call() { xprop -root -f _NIRUBAR_AUDIO 8u -set _NIRUBAR_AUDIO '{"microphone":[],"camera":[],"audio_known":true,"audio_missing":false}'; }

for p in _NIRUWM_DESKTOP_MODE _NIRUWM_MODE_SAVED _NIRU_IDLE_INHIBIT _NET_SUPPORTING_WM_CHECK _NIRUBAR_AUDIO; do
    xprop -root -remove "$p" 2>/dev/null || :
done
"$BIN/niruwm" --check-config >/dev/null 2>"$T/err" || fail "[modes.auto_meeting] refused: $(cat "$T/err")"
ok 'niruwm --check-config accepts [modes.auto_meeting]'
no_call
"$BIN/niruwm" >>"$T/wm.log" 2>&1 &
WM=$!
i=0
until xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q 'window id'; do
    i=$((i + 1)); [ $i -lt 100 ] || fail 'niruwm did not start'; sleep 0.1
done

# This computer's baseline (DND off, power-saver, microphone muted), then DND
# on by hand outside any mode.
ctl mode set evening
applied evening
ctl mode default
applied default
echo on > "$S/dnd"

# ── A call: meeting, and back exactly ──────────────────────────────────────
publish 'Chromium:helium'
applied meeting
active meeting auto:call
is dnd meeting 'call'; is power balanced 'call'; is source_mute 1 'call (the microphone stays muted)'
[ "$(root _NIRU_IDLE_INHIBIT)" = '"mode"' ] || fail "the call's meeting does not keep the screen awake"
[ -s "$XDG_STATE_HOME/niruwm/auto-meeting" ] || fail 'the mode before the call is not kept'
ok 'call in Helium: meeting mode, DND meeting, balanced, screen awake, microphone left muted'
no_call
sleep 1
active meeting auto:call
applied default
is dnd on 'after the call (DND as before)'; is power power-saver 'after the call'
root _NIRU_IDLE_INHIBIT | grep -q mode && fail 'the screen is still kept awake after the call'
[ ! -e "$XDG_STATE_HOME/niruwm/auto-meeting" ] || fail 'the kept mode file stays after the call'
ok 'call ended: default again, DND on (as before the call), power-saver'

# ── Short captures and DAWs ────────────────────────────────────────────────
publish 'Chromium:helium'
sleep 0.4
no_call
sleep 2.5
active default manual
ok 'a capture shorter than start_seconds does nothing'
publish 'REAPER:reaper' 'Ardour:ardour-8' 'REAPER:wine64-preloader' 'PipeWire ALSA [jackd]:jackd'
sleep 3
active default manual
is dnd on 'DAW capture'
no_call
ok 'REAPER, Ardour, Wine and JACK captures never start meeting mode'

# ── Strict focus stays strict ──────────────────────────────────────────────
ctl mode set strict
applied strict
publish 'Microsoft Teams:teams-for-linux'
sleep 2.5
active strict manual
no_call
sleep 3
active strict manual
is dnd hold 'strict after a call'
ok 'from strict nothing changes during or after a call'
ctl mode default
applied default

# ── A mode chosen during the call stays ────────────────────────────────────
publish 'ZOOM VoiceEngine:zoom'
applied meeting
ctl mode set evening
applied evening
no_call
sleep 3
active evening manual
ok 'a mode chosen during the call stays after it'
ctl mode set focus
applied focus

# ── From focus and back to focus ───────────────────────────────────────────
publish 'Firefox:firefox'
applied meeting
active meeting auto:call
no_call
applied focus
active focus manual
is dnd on 'focus after the call'
ok 'from focus: meeting during the call, focus again after it'
ctl mode default
applied default

# ── DND changed during the call stays ──────────────────────────────────────
echo off > "$S/dnd"
publish 'Slack:slack'
applied meeting
echo off > "$S/dnd"
no_call
applied default
sleep 0.3
is dnd off 'DND turned off during the call'
ok 'DND changed by hand during the call stays'

# ── A new manager during the call (restart in place) ───────────────────────
ctl mode set focus
applied focus
publish 'Chromium:helium'
applied meeting
kill "$WM"; wait "$WM" 2>/dev/null || :
xprop -root -remove _NET_SUPPORTING_WM_CHECK 2>/dev/null || :
"$BIN/niruwm" >>"$T/wm.log" 2>&1 &
WM=$!
i=0
until xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q 'window id'; do
    i=$((i + 1)); [ $i -lt 100 ] || fail 'niruwm did not start again'; sleep 0.1
done
active meeting auto:call
no_call
applied focus
active focus manual
ok 'a restart in place during the call still gives focus back after it'
ctl mode default
applied default

# ── Turned off ─────────────────────────────────────────────────────────────
write_config false
ctl reload
sleep 0.5
publish 'Chromium:helium'
sleep 3
active default manual
no_call
ok 'enabled = false: a call changes nothing'

printf 'auto-meeting: all ok\n'
