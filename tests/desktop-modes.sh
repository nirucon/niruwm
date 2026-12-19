#!/bin/sh
# Desktop modes with per-computer baselines (NIRUWM 0.47), end to end in a
# private X server: NIRUWM runs, `niructl mode ...` switches, and fake
# wpctl, powerprofilesctl, nirunotify, ddcutil and a fake sysfs backlight
# record what the modes did.
#
# - the first mode change captures ~/.config/niruwm/mode-baseline.toml;
# - meeting: DND meeting, microphone unmuted, balanced, screen kept awake;
# - evening after meeting: brightness 40 on every screen, volume baseline
#   -10, and meeting's microphone and DND are gone (never stacks): the same
#   state as default then evening;
# - strict: DND hold and `bar: strict` in mode status; Super+Ctrl+Escape and
#   `niructl mode normal` both end it;
# - a custom mode from [[modes.custom]] and an override of a built-in one;
# - the mode survives a new X session (the state file), an expired timed
#   mode does not;
# - ddcutil detect runs once (cached), never on a timer;
# - `niructl brightness list --json` lists the panel and the DDC screen.
#
# Usage: tests/desktop-modes.sh BINDIR   (DISPLAY must be a private X server)
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=$(CDPATH='' cd -- "${1:?usage: desktop-modes.sh BINDIR}" && pwd)
[ -n "${DISPLAY:-}" ] || { printf 'desktop-modes: not-run (no DISPLAY)\n'; exit 0; }
case "$DISPLAY" in :0|:0.0) printf 'desktop-modes: refusing to run on :0\n' >&2; exit 2 ;; esac
command -v xprop >/dev/null 2>&1 || { printf 'desktop-modes: not-run (no xprop)\n'; exit 0; }

T=$(mktemp -d "${TMPDIR:-/tmp}/niruwm-modes.XXXXXX")
WM=
cleanup() {
    [ -z "$WM" ] || kill "$WM" 2>/dev/null || :
    rm -rf "$T"
}
trap cleanup EXIT HUP INT TERM
mkdir -p "$T/bin" "$T/home/.config/niruwm" "$T/state" "$T/run" "$T/dev" "$T/backlight/intel_backlight" "$T/s"
chmod 700 "$T/run"
: > "$T/dev/i2c-6"
S=$T/s
LOG=$T/calls.log
: > "$LOG"
echo 0.50 > "$S/sink"; echo 0 > "$S/sink_mute"
echo 0.70 > "$S/source"; echo 1 > "$S/source_mute"
echo balanced > "$S/power"
echo off > "$S/dnd"
echo 60 > "$S/ddc"
echo 100 > "$T/backlight/intel_backlight/max_brightness"
echo 100 > "$T/backlight/intel_backlight/brightness"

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
cat > "$T/bin/ddcutil" <<EOF
#!/bin/sh
echo "ddcutil \$*" >> "$LOG"
while [ \$# -gt 0 ]; do
  case "\$1" in
    detect) printf 'Display 1\n   I2C bus:  /dev/i2c-6\n   DRM connector:  card0-DP-9\n   Monitor:  DEL:DELL U2720Q:X1\n'; exit 0 ;;
    getvcp) echo "VCP 10 C \$(cat $S/ddc) 100"; exit 0 ;;
    setvcp) echo "\$3" > "$S/ddc"; exit 0 ;;
  esac
  shift
done
exit 1
EOF
chmod 755 "$T/bin"/*

export PATH="$T/bin:$BIN:/usr/local/bin:/usr/bin:/bin" NIRUCTL_NO_NOTICES=1 HOME="$T/home" \
    XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run" \
    NIRUCTL_BACKLIGHT_DIR="$T/backlight" NIRUCTL_DEV_DIR="$T/dev"
cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<'CFG'
terminal = ["true"]
launcher = ["true"]
[wallpaper]
[bar]
enabled = false
quiet_hide = ["weather", "media"]
[bar.contextual]
media = false
[bar.history]
enabled = true
keep_hours = 24
[nightlight]
mode = "manual"
latitude = 59.33
longitude = 18.07
[studio]
auto_enable = false
[modes.focus]
brightness_delta = -30
[[modes.custom]]
name = "reading"
label = "Reading"
icon = "night-light"
brightness = 55
volume = 20
bar = "quiet"
CFG

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    printf -- '--- calls ---\n' >&2; tail -n 40 "$LOG" >&2
    printf -- '--- niruwm ---\n' >&2; tail -n 30 "$T/wm.log" >&2 2>/dev/null || :
    exit 1
}
ok() { printf 'OK   %s\n' "$*"; }
root() { xprop -root "$1" 2>/dev/null | sed -n 's/^[^=]*= //p'; }
start_wm() {
    "$BIN/niruwm" >>"$T/wm.log" 2>&1 &
    WM=$!
    i=0
    until xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q 'window id'; do
        i=$((i + 1)); [ $i -lt 100 ] || fail 'niruwm did not start'; sleep 0.1
    done
}
stop_wm() {
    kill "$WM" 2>/dev/null || :
    wait "$WM" 2>/dev/null || :
    WM=
    # The next manager is on a new X server: nothing on the root.
    xprop -root -remove _NET_SUPPORTING_WM_CHECK 2>/dev/null || :
}
# Wait until mode apply recorded MODE.
applied() {
    i=0
    until root _NIRUWM_MODE_SAVED | grep -q "applied=$1\\\\n"; do
        i=$((i + 1)); [ $i -lt 100 ] || fail "mode $1 was not applied (saved: $(root _NIRUWM_MODE_SAVED))"; sleep 0.1
    done
    sleep 0.3
}
ctl() { "$BIN/niructl" "$@" >"$T/out" 2>"$T/err" || fail "niructl $* failed: $(cat "$T/err")"; }
is() { # FILE VALUE WHAT
    [ "$(cat "$S/$1")" = "$2" ] || fail "$3: $1 is $(cat "$S/$1"), expected $2"
}
panel() { cat "$T/backlight/intel_backlight/brightness"; }
state() { printf '%s|' "$(cat "$S/sink")" "$(cat "$S/source_mute")" "$(cat "$S/power")" "$(cat "$S/dnd")" "$(cat "$S/ddc")" "$(panel)"; }

# A fresh X session: nothing left on the root by an earlier run.
for p in _NIRUWM_DESKTOP_MODE _NIRUWM_MODE_SAVED _NIRU_IDLE_INHIBIT _NET_SUPPORTING_WM_CHECK; do
    xprop -root -remove "$p" 2>/dev/null || :
done

# ── Lists without a manager ────────────────────────────────────────────────
ctl brightness list --json
grep -q '"kind":"backlight"' "$T/out" || fail "no panel in brightness list: $(cat "$T/out")"
grep -q '{"kind":"ddc","label":"DELL U2720Q","name":"DP-9","percent":60}' "$T/out" ||
    fail "no DDC screen in brightness list: $(cat "$T/out")"
ctl brightness list --json
[ "$(grep -c 'ddcutil.* detect' "$LOG")" = 1 ] || fail 'ddcutil detect ran twice (no cache)'
ok 'brightness list: panel and DDC screen, detect cached'
ctl brightness set 30 --display DP-9
is ddc 30 'brightness set --display'
ctl brightness set 60 --display DP-9
ok 'brightness set --display DP-9'

"$BIN/niruwm" --check-config >/dev/null 2>"$T/err" || fail "nirubar's [bar] keys are refused: $(cat "$T/err")"
ok 'niruwm --check-config accepts quiet_hide, [bar.contextual] and [bar.history]'
start_wm
ctl mode list --json
for want in '"name":"default"' '"name":"strict"' '"label":"Strict focus"' '"nirufont":"eye-off"' \
    '"name":"evening"' '"nirufont":"night-light"' '"name":"reading"' '"custom":true' '"bar":"strict"'; do
    grep -q "$want" "$T/out" || fail "mode list lacks $want: $(cat "$T/out")"
done
names=$(grep -o '"name":"[a-z-]*"' "$T/out" | cut -d'"' -f4 | tr '\n' ' ')
[ "$names" = "default meeting focus strict studio evening present game reading " ] ||
    fail "menu order: $names"
ok 'mode list: built-in order, custom mode, bar and nirufont fields'
[ ! -e "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" ] || fail 'a baseline before any mode'

# ── Meeting: the baseline is captured first ─────────────────────────────────
ctl mode set meeting
applied meeting
[ -s "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" ] || fail 'no baseline captured'
grep -q 'volume = 50' "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" || fail 'baseline volume'
grep -q 'mic_muted = true' "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" || fail 'baseline mic'
grep -q 'DP-9 = 60' "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" || fail "baseline ddc: $(cat "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml")"
is dnd meeting meeting; is source_mute 0 meeting; is power balanced meeting
[ "$(root _NIRU_IDLE_INHIBIT)" = '"mode"' ] || fail "meeting does not keep the screen awake: $(root _NIRU_IDLE_INHIBIT)"
ok 'meeting: baseline captured, DND meeting, microphone on, screen awake'

# ── Evening after meeting: nothing of meeting stays ─────────────────────────
ctl mode set evening
applied evening
is dnd off evening; is source_mute 1 evening; is sink 0.40 evening; is ddc 40 evening
[ "$(panel)" -lt 100 ] || fail 'evening did not dim the panel'
root _NIRU_IDLE_INHIBIT | grep -q mode && fail 'evening kept meeting'"'"'s idle inhibit'
via_meeting=$(state)
if command -v gammastep >/dev/null 2>&1; then
    [ "$(cat "$XDG_STATE_HOME/niruwm/nightlight" 2>/dev/null)" = 2700 ] ||
        fail "evening did not set the night light to 2700 K: $(cat "$XDG_STATE_HOME/niruwm/nightlight" 2>&1)"
    ok 'evening: night light 2700 K'
fi
ok 'evening after meeting: 40 %, volume -10, microphone and DND back to the baseline'

# ── Strict focus and its ways out ───────────────────────────────────────────
ctl mode set strict
applied strict
is dnd hold strict; is ddc 60 strict; is sink 0.50 strict
ctl mode status --json
grep -q '"active":"strict"' "$T/out" && grep -q '"bar":"strict"' "$T/out" || fail "mode status: $(cat "$T/out")"
if command -v gammastep >/dev/null 2>&1; then
    [ ! -e "$XDG_STATE_HOME/niruwm/nightlight" ] || fail 'strict kept the night light of evening'
fi
ok 'strict: DND hold, bar strict, brightness, volume and night light back to the baseline'
if command -v xdotool >/dev/null 2>&1; then
    xdotool key super+ctrl+Escape
    applied default
    is dnd off 'Super+Ctrl+Escape'
    ok 'Super+Ctrl+Escape ends strict focus'
    ctl mode set strict
    applied strict
fi
ctl mode normal
applied default
is dnd off 'mode normal'
ctl mode status --json
grep -q '"active":"default"' "$T/out" && grep -q '"bar":"full"' "$T/out" || fail "after default: $(cat "$T/out")"
ok 'mode normal (alias of default) ends strict focus'

# ── Never stacks: default then evening is evening after meeting ─────────────
ctl mode set evening
applied evening
[ "$(state)" = "$via_meeting" ] || fail "default -> evening $(state) differs from meeting -> evening $via_meeting"
ok 'never stacks: meeting -> evening equals default -> evening'

# ── An override and a custom mode ───────────────────────────────────────────
ctl mode set focus
applied focus
is dnd on focus; is ddc 30 'focus with brightness_delta = -30'; is sink 0.50 focus
ctl mode set reading
applied reading
is ddc 55 reading; is sink 0.20 reading; is dnd off reading
ok 'the [modes.focus] override and the custom mode apply'

# ── Persistence across a new X session ──────────────────────────────────────
ctl mode set strict --minutes 30
applied strict
grep -q 'name=strict' "$XDG_STATE_HOME/niruwm/desktop-mode" || fail 'no state file'
stop_wm
xprop -root -remove _NIRUWM_DESKTOP_MODE; xprop -root -remove _NIRUWM_MODE_SAVED
echo off > "$S/dnd"
start_wm
applied strict
is dnd hold 'strict restored after a new session'
ok 'the mode and its timer survive a new X session'
stop_wm
xprop -root -remove _NIRUWM_DESKTOP_MODE; xprop -root -remove _NIRUWM_MODE_SAVED
printf 'version=1\nname=focus\nsince=1\nuntil=2\n' > "$XDG_STATE_HOME/niruwm/desktop-mode"
start_wm
sleep 1
ctl mode status
[ "$(cat "$T/out")" = default ] || fail "an expired mode came back: $(cat "$T/out")"
ok 'an expired timed mode is dropped at start'

# ── Baseline commands ───────────────────────────────────────────────────────
ctl mode baseline show --json
grep -q '"saved":true' "$T/out" || fail "baseline show: $(cat "$T/out")"
ctl mode baseline reset
[ ! -e "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" ] || fail 'baseline reset kept the file'
ctl mode baseline save
grep -q 'power_profile = ' "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" || fail 'baseline save'
ok 'mode baseline show, reset and save'
# 0.53: on a laptop whose battery settings chose the profile, the baseline
# stores `auto`, never the profile the automation set.
mkdir -p "$T/supply/BAT0" "$T/supply/AC"
printf 'Battery\n' > "$T/supply/BAT0/type"
printf '80\n' > "$T/supply/BAT0/capacity"
printf 'Mains\n' > "$T/supply/AC/type"
printf '0\n' > "$T/supply/AC/online"
NIRUCTL_POWER_SUPPLY=$T/supply "$BIN/niructl" mode baseline save >"$T/out" 2>"$T/err" \
    || fail "baseline save on battery: $(cat "$T/err")"
grep -qx 'power_profile = "auto"' "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml" \
    || fail "baseline kept the automatic profile: $(cat "$XDG_CONFIG_HOME/niruwm/mode-baseline.toml")"
ok 'a baseline saved on battery leaves the profile to the battery settings'
[ "$(grep -c 'ddcutil.* detect' "$LOG")" = 1 ] || fail 'ddcutil detect ran again'
ok 'ddcutil detect ran once in the whole test'
printf 'desktop-modes: all passed\n'
