#!/bin/sh
# Brightness on the eye's scale and software dimming below the backlight
# floor (NIRUWM 0.45.0), against a fake sysfs backlight and the gamma of the
# X server in DISPLAY (a private Xvfb; never a real screen).
#
# - the percent follows brightnessctl -e (exponent 4) and round-trips;
# - 0 to 9 % keep the backlight at its floor (raw 1) and dim the picture
#   through the gamma: 5 % = 0.725, 0 % = 0.45, never darker;
# - the night light and the dim share one gamma: night light on keeps the
#   dim, a brightness step keeps the tint, night light off keeps the dim;
# - back at 10 % the ramps are neutral again;
# - a dim written for another X server does not count;
# - dim_below_floor = false: 0 % is the floor and nothing is dimmed.
#
# The X server must take the gammastep calls, but the gamma it reports back
# is not used: Xvfb returns unreliable ramps (measured: a ramp set to 0.6 by
# xrandr itself reads back as 0.0). A logging wrapper records every gammastep
# call instead, and that is what the checks look at: the dim (-b) and tint
# (-t) of each call, and that no call in between resets the ramps (a flash).
#
# Usage: tests/brightness.sh BINDIR   (DISPLAY must be a private X server)
set -eu
BIN=${1:?usage: brightness.sh BINDIR}
[ -n "${DISPLAY:-}" ] || { printf 'brightness: not-run (no DISPLAY)\n'; exit 0; }
case "$DISPLAY" in :0|:0.0) printf 'brightness: refusing to run on :0\n' >&2; exit 2 ;; esac
command -v xrandr >/dev/null 2>&1 || { printf 'brightness: not-run (no xrandr)\n'; exit 0; }
command -v gammastep >/dev/null 2>&1 || { printf 'brightness: not-run (gammastep absent)\n'; exit 0; }
output=$(xrandr 2>/dev/null | sed -n 's/^\([A-Za-z0-9-]*\) connected.*/\1/p' | head -n1)
[ -n "$output" ] || { printf 'brightness: not-run (no connected output)\n'; exit 0; }
xrandr --output "$output" --gamma 1.0:1.0:1.0 --brightness 1 >/dev/null 2>&1 || {
    printf 'brightness: not-run (display refuses a gamma change)\n'; exit 0; }

T=$(mktemp -d)
trap 'rm -rf "$T"; xrandr --output "$output" --gamma 1.0:1.0:1.0 --brightness 1 >/dev/null 2>&1 || :' EXIT HUP INT TERM
real=$(command -v gammastep)
mkdir -p "$T/bin"
cat > "$T/bin/gammastep" <<WRAP
#!/bin/sh
printf '%s\n' "\$*" >> "$T/gammastep.log"
exec "$real" "\$@"
WRAP
chmod +x "$T/bin/gammastep"
export PATH="$T/bin:/usr/local/bin:/usr/bin:/bin" NIRUCTL_NO_NOTICES=1 HOME="$T/home" \
    XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run" \
    NIRUCTL_BACKLIGHT_DIR="$T/backlight"
mkdir -p "$XDG_CONFIG_HOME/niruwm" "$XDG_RUNTIME_DIR" "$T/backlight/amdgpu_bl0"
chmod 700 "$XDG_RUNTIME_DIR"
: > "$T/gammastep.log"
dev=$T/backlight/amdgpu_bl0
echo 65535 > "$dev/max_brightness"
echo 65535 > "$dev/brightness"
cfg() {
    cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<CFG
[nightlight]
latitude = 59.33
longitude = 18.07
temperature = 3400
mode = "manual"
[brightness]
dim_below_floor = $1
CFG
}
cfg true

fail() { printf 'FAIL: %s\n' "$*" >&2; sed 's/^/  gammastep /' "$T/gammastep.log" >&2; exit 1; }
calls() { grep -c . "$T/gammastep.log" || :; }
last() { tail -n 1 "$T/gammastep.log"; }
ctl() { "$BIN/niructl" brightness "$@" >/dev/null 2>"$T/err" || fail "niructl brightness $* failed: $(cat "$T/err")"; }
status() { "$BIN/niructl" brightness status 2>/dev/null; }
raw() { cat "$dev/brightness"; }
expect() { # PERCENT RAW
    [ "$(status)" = "$1%" ] || fail "status $(status), expected $1%"
    [ "$(raw)" = "$2" ] || fail "raw $(raw) at $1%, expected $2"
}
# The last gammastep call set this dim and this temperature (one call).
expect_gamma() { # DIM KELVIN
    last | grep -q -- "-P .*-t $2:$2 -b $1:$1 -o" || fail "last gammastep call: $(last); expected dim $1 at $2 K"
}

ctl set 100; expect 100 65535
# (40/90)^4 x 65534 + 1 = 2558: the curve, not 50 % of the raw range.
ctl set 50; expect 50 2558
ctl up; expect 55 4097
ctl set 10; expect 10 1
[ "$(calls)" = 0 ] || fail 'brightness above the floor touched the gamma'
ctl down; expect 5 1; expect_gamma 0.725 6500
ctl down; expect 0 1; expect_gamma 0.450 6500
n=$(calls)
ctl down; expect 0 1
[ "$(calls)" = "$n" ] || fail 'a step that changes nothing called gammastep'

"$BIN/niructl" nightlight on >/dev/null 2>"$T/err" || fail "nightlight on failed: $(cat "$T/err")"
expect_gamma 0.450 3400
ctl up; expect 5 1; expect_gamma 0.725 3400
"$BIN/niructl" nightlight off >/dev/null 2>&1 || fail 'nightlight off failed'
expect_gamma 0.725 6500
ctl up; expect 10 1
last | grep -q -- '-m randr -x' || fail "back at 10 % the ramps were not reset: $(last)"
[ ! -e "$XDG_STATE_HOME/niruwm/brightness/dim" ] || fail 'dim file left at 10 %'
# No call ever reset the ramps between two dimmed states (a flash), and no
# call dimmed below the floor of 0.45.
awk '/-x/ { x = NR } /-b / { if (x && x == NR - 1 && prev) bad = 1; prev = 1 } END { exit bad }' "$T/gammastep.log" ||
    fail 'a reset came between two dimmed calls'
if grep -o -- '-b [0-9.]*' "$T/gammastep.log" | awk '{ if ($2 + 0 < 0.449) bad = 1 } END { exit !bad }'; then
    fail 'a call dimmed below 0.45'
fi

# A dim from an earlier X server (an old login) does not count.
ctl set 0
mkdir -p "$XDG_STATE_HOME/niruwm/brightness"
echo "0.450 :0/1/1" > "$XDG_STATE_HOME/niruwm/brightness/dim"
[ "$(status)" = "10%" ] || fail "a foreign dim counted: $(status)"
"$BIN/niructl" brightness info | grep -q 'software dim: 1.000' || fail 'info shows a foreign dim'
rm -f "$XDG_STATE_HOME/niruwm/brightness/dim"

cfg false
"$BIN/niruwm" --check-config >/dev/null 2>&1 || fail 'dim_below_floor = false is not accepted'
n=$(calls)
ctl set 0; expect 0 1
ctl set 50; expect 50 4097
# The first raw step above the floor is already 6 % on the eye's scale.
ctl set 0; ctl up; expect 6 2
[ "$(calls)" = "$n" ] || fail 'dim_below_floor = false touched the gamma'
printf 'brightness: ok\n'
