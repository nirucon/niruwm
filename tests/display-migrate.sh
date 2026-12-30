#!/bin/sh
# `niructl display doctor [--fix]` and profiles saved before screen
# identities (pre-0.17, connector only). othala's case: a login profile for
# two HP screens (the upper one inverted) and later a Dell P3425WE on the
# same DisplayPort. No X server: a fake `xrandr` answers `--query` and
# `--verbose` (with EDIDs) and refuses every change, so the doctor is seen
# never touching a screen.
# Its own process group: whatever it starts ends with it (tests/pgroup.sh).
# shellcheck disable=SC1091
. "$(dirname "$0")/pgroup.sh"
set -eu
BIN=${1:?usage: display-migrate.sh /absolute/path/to/niructl}
command -v python3 >/dev/null || { echo "SKIP: python3 is not installed"; exit 0; }
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT INT TERM
export HOME=$T/home XDG_CONFIG_HOME=$T/home/.config XDG_STATE_HOME=$T/state XDG_RUNTIME_DIR=$T/run
unset DISPLAY
mkdir -p "$XDG_CONFIG_HOME/niruwm" "$T/bin" "$T/run"
CFG=$XDG_CONFIG_HOME/niruwm/displays.toml
fail() { echo "FAIL: $*" >&2; exit 1; }

# An EDID block (128 bytes) as xrandr --verbose prints it.
edid() { # MANUFACTURER PRODUCT_CODE MODEL SERIAL
  python3 - "$@" <<'PY'
import sys
m, code, model, serial = sys.argv[1], int(sys.argv[2], 16), sys.argv[3], sys.argv[4]
b = bytearray(128)
b[0:8] = bytes([0, 255, 255, 255, 255, 255, 255, 0])
mid = ((ord(m[0]) - 64) << 10) | ((ord(m[1]) - 64) << 5) | (ord(m[2]) - 64)
b[8], b[9] = mid >> 8, mid & 0xFF
b[10], b[11] = code & 0xFF, code >> 8
b[18] = 1
for at, tag, text in ((54, 0xFC, model), (72, 0xFF, serial)):
    b[at + 3] = tag
    b[at + 5:at + 18] = (text + "\n").ljust(13).encode()[:13]
b[127] = (-sum(b[:127])) & 0xFF
h = b.hex()
for i in range(0, 256, 32):
    print("\t\t" + h[i:i + 32])
PY
}
HP_UPPER=$(edid HPN 3a4b "HP E27q G5" CN42UPPER)
HP_LOWER=$(edid HPN 3a4b "HP E27q G5" CN42LOWER)
DELL=$(edid DEL 42c3 "DELL P3425WE" D1D1D1)

# The two setups: both HP screens, or the Dell alone on DisplayPort-5.
cat > "$T/hp.query" <<'EOF'
Screen 0: minimum 320 x 200, current 2560 x 2880, maximum 16384 x 16384
DisplayPort-4 connected primary 2560x1440+0+1440 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440     59.95*+  74.97
   1920x1080     60.00
DisplayPort-5 connected 2560x1440+0+0 inverted (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440     59.95*+  74.97
   1920x1080     60.00
EOF
{
  echo "Screen 0: minimum 320 x 200, current 2560 x 2880, maximum 16384 x 16384"
  echo "DisplayPort-4 connected primary 2560x1440+0+1440 (0x4a) normal (normal left inverted right x axis y axis) 597mm x 336mm"
  echo "	EDID:"; echo "$HP_LOWER"
  echo "DisplayPort-5 connected 2560x1440+0+0 (0x4b) inverted (normal left inverted right x axis y axis) 597mm x 336mm"
  echo "	EDID:"; echo "$HP_UPPER"
} > "$T/hp.verbose"
cat > "$T/dell.query" <<'EOF'
Screen 0: minimum 320 x 200, current 3440 x 1440, maximum 16384 x 16384
DisplayPort-4 disconnected (normal left inverted right x axis y axis)
DisplayPort-5 connected primary 3440x1440+0+0 (normal left inverted right x axis y axis) 800mm x 335mm
   3440x1440     59.97*+  99.98
   2560x1440     59.95
   1920x1080     60.00
EOF
{
  echo "Screen 0: minimum 320 x 200, current 3440 x 1440, maximum 16384 x 16384"
  echo "DisplayPort-4 disconnected (normal left inverted right x axis y axis)"
  echo "DisplayPort-5 connected primary 3440x1440+0+0 (0x4b) normal (normal left inverted right x axis y axis) 800mm x 335mm"
  echo "	EDID:"; echo "$DELL"
} > "$T/dell.verbose"
cat > "$T/bin/xrandr" <<EOF
#!/bin/sh
setup=\$(cat "$T/setup")
case "\${1:-}" in
  ""|--query|-q) exec cat "$T/\$setup.query" ;;
  --verbose) exec cat "$T/\$setup.verbose" ;;
  *) echo "\$*" >> "$T/changes"; exit 1 ;;
esac
EOF
chmod +x "$T/bin/xrandr"
export PATH="$T/bin:$PATH"

# othala's login profile from before 0.17.
cat > "$CFG" <<'EOF'
startup_profile = "Two screens"

[[profile]]
name = "Two screens"

[[profile.outputs]]
name = "DisplayPort-4"
mode = "2560x1440"
rate = 59.95
position = "0x1440"
rotation = "normal"
primary = true

[[profile.outputs]]
name = "DisplayPort-5"
mode = "2560x1440"
rate = 59.95
position = "0x0"
rotation = "inverted"
primary = false
EOF
cp "$CFG" "$T/original.toml"

# The Dell alone: the doctor says what --fix would do and changes nothing.
echo dell > "$T/setup"
"$BIN" display doctor > "$T/out" || { cat "$T/out"; fail "display doctor failed"; }
grep -q '^fix: profile Two screens: flag as made for other screens (DEL DELL P3425WE (serial …D1D1) on DisplayPort-5 runs 3440x1440 natively, the profile sets 2560x1440)' "$T/out" \
  || { cat "$T/out"; fail "the doctor did not say it would flag the HP profile"; }
grep -q '^niructl display doctor --fix does this' "$T/out" || fail "no hint about --fix"
grep -q '^no problems found' "$T/out" && fail "a pending fix is not 'no problems'"
cmp -s "$CFG" "$T/original.toml" || fail "plain doctor changed displays.toml"
[ ! -e "$XDG_STATE_HOME/niruwm/display-backups" ] || fail "plain doctor made a backup"
"$BIN" display doctor --json > "$T/json"
python3 - "$T/json" <<'PY' || fail "doctor --json lacks the migration"
import json, sys
d = json.load(open(sys.argv[1]))
p = d["profiles"][0]
assert p["migration"]["action"] == "flag", p
assert p["stale"] is None and d["fix"] and d["fixed"] == [] and d["backup"] is None, d
PY
# Even before --fix the login does not apply it.
if "$BIN" display startup apply > "$T/out" 2>&1; then fail "the stale startup profile was applied"; fi
grep -q 'startup display profile Two screens is not applied: it was saved without screen identities, for other screens' "$T/out" \
  || { cat "$T/out"; fail "the login refusal does not say why"; }
echo 'PASS: doctor reports the HP profile on the Dell and the login refuses it'

# --fix: a byte-for-byte backup first, then the flag.
"$BIN" display doctor --fix > "$T/out"
grep -q '^fixed: profile Two screens: flagged as made for other screens' "$T/out" || { cat "$T/out"; fail "no fixed line"; }
backup=$(sed -n 's/^backup: //p' "$T/out")
[ -f "$backup" ] || fail "no backup file: $backup"
cmp -s "$backup" "$T/original.toml" || fail "the backup is not the original file"
grep -q '^stale = "DEL DELL P3425WE' "$CFG" || { cat "$CFG"; fail "the flag was not written"; }
grep -q '^startup_profile = "Two screens"' "$CFG" || fail "the startup choice was lost"
grep -q '^problem: profile Two screens: made for other screens' "$T/out" || { cat "$T/out"; fail "a flagged profile is not reported"; }
# Nothing more to do: no second backup.
"$BIN" display doctor --fix > "$T/out"
grep -q '^fixed:' "$T/out" && fail "a second --fix changed something"
[ "$(find "$XDG_STATE_HOME/niruwm/display-backups" -type f | wc -l)" -eq 1 ] || fail "a second backup was made"
echo 'PASS: --fix backs the file up and flags the profile once'

# The HP screens again: --fix upgrades the entries to their identities and
# lifts the flag; the login profile applies by identity from now on.
echo hp > "$T/setup"
"$BIN" display doctor > "$T/out"
grep -q '^fix: profile Two screens: upgrade to screen identities (HPN HP E27q G5 (serial …OWER) on DisplayPort-4, HPN HP E27q G5 (serial …PPER) on DisplayPort-5)' "$T/out" \
  || { cat "$T/out"; fail "the doctor did not offer the upgrade"; }
"$BIN" display doctor --fix > "$T/out"
grep -q '^fixed: profile Two screens: upgraded to screen identities' "$T/out" || { cat "$T/out"; fail "not upgraded"; }
grep -q '^stale' "$CFG" && fail "the flag stayed"
[ "$(grep -c '^serial = "CN42' "$CFG")" -eq 2 ] || { cat "$CFG"; fail "the identities were not saved"; }
[ "$(find "$XDG_STATE_HOME/niruwm/display-backups" -type f | wc -l)" -eq 2 ] || fail "the upgrade made no backup"
"$BIN" display doctor > "$T/out"
grep -q '^no problems found' "$T/out" || { cat "$T/out"; fail "the upgraded profile still has findings"; }
# Upgraded, it never fits the Dell by its connector again.
echo dell > "$T/setup"
"$BIN" display doctor > "$T/out"
grep -q '^  Two screens: missing' "$T/out" || { cat "$T/out"; fail "the upgraded profile fits the Dell"; }
grep -q '^fix:' "$T/out" && fail "an upgraded profile needs no fix"
[ ! -e "$T/changes" ] || { cat "$T/changes"; fail "the doctor changed a screen"; }
echo 'PASS: --fix upgrades the profile on its own monitors'
echo "display migration PASS"
