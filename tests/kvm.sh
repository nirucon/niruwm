#!/bin/sh
# The monitor KVM keys (NIRUWM 0.57): niructl kvm setup learns each
# computer's input from the monitor, switch sets VCP 0x60, and the keys do
# nothing and leave the cheat sheet while the monitor is not connected.
# Offline: a fake ddcutil and a fake /sys/class/drm with a generated EDID;
# no real monitor is ever asked.
#
# Usage: tests/kvm.sh NIRUCTL
set -eu
CTL=$(command -v "${1:?usage: kvm.sh NIRUCTL}")
command -v python3 >/dev/null 2>&1 || { echo 'kvm: not-run (no python3 for the EDID)'; exit 0; }
T=$(mktemp -d "${TMPDIR:-/tmp}/niruwm-kvm.XXXXXX")
trap 'rm -rf "$T"' EXIT HUP INT TERM
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
mkdir -p "$T/bin" "$T/home/.config/niruwm" "$T/run" "$T/dev" "$T/drm/card1-DP-1" "$T/drm/card1-eDP-1" "$T/drm/card1-HDMI-A-1"
chmod 700 "$T/run"
: > "$T/dev/i2c-6"
LOG=$T/ddc.log; : > "$LOG"
echo 1b > "$T/cur"
# edid MAKER CODE MODEL SERIAL FILE: a 128-byte base block.
edid() {
  python3 - "$@" <<'PY'
import sys
maker, code, model, serial, out = sys.argv[1:]
b = bytearray(128)
b[0:8] = bytes([0, 255, 255, 255, 255, 255, 255, 0])
m = 0
for ch in maker:
    m = (m << 5) | (ord(ch) - 64)
b[8], b[9] = m >> 8, m & 255
c = int(code, 16); b[10], b[11] = c & 255, c >> 8
b[16], b[17], b[18], b[19] = 1, 33, 1, 4
def desc(at, tag, text):
    t = text.encode()[:13]
    t = t + (b"\n" + b" " * 12 if len(t) < 13 else b"")
    b[at:at + 18] = bytes([0, 0, 0, tag, 0]) + t[:13]
desc(54, 0xfc, model); desc(72, 0xff, serial); desc(90, 0x10, ""); desc(108, 0x10, "")
b[127] = (256 - sum(b[:127]) % 256) % 256
open(out, "wb").write(bytes(b))
PY
}
edid DEL 42ab 'DELL P3425WE' TESTSERIAL1 "$T/drm/card1-DP-1/edid"
edid BOE 0a1b '' '' "$T/drm/card1-eDP-1/edid"
edid HPN 3344 'HP E24' HPSERIAL "$T/drm/card1-HDMI-A-1/edid"
echo connected > "$T/drm/card1-DP-1/status"
echo connected > "$T/drm/card1-eDP-1/status"
echo disconnected > "$T/drm/card1-HDMI-A-1/status"
cat > "$T/bin/ddcutil" <<EOS
#!/bin/sh
echo "\$*" >> "$LOG"
for a in "\$@"; do
  case "\$a" in
    detect) printf 'Display 1\n   I2C bus:  /dev/i2c-6\n   DRM connector:  card1-DP-1\n   Monitor:  DEL:DELL P3425WE:TESTSERIAL1\n'; exit 0 ;;
    capabilities) printf 'Model: DELL P3425WE\nVCP Features:\n   Feature: 10 (Brightness)\n   Feature: 60 (Input Source)\n      Values:\n         0f: DisplayPort-1\n         11: HDMI-1\n         1b: Unrecognized value\n'; exit 0 ;;
    getvcp) echo "VCP 60 SNC x\$(cat "$T/cur")"; exit 0 ;;
    setvcp) eval "v=\\\${\$#}"; echo "\${v#0x}" > "$T/cur"; exit 0 ;;
  esac
done
exit 1
EOS
chmod 755 "$T/bin/ddcutil"
export PATH="$T/bin:/usr/local/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/home/.config" \
  XDG_STATE_HOME="$T/state" XDG_DATA_HOME="$T/data" XDG_RUNTIME_DIR="$T/run" \
  NIRUCTL_DEV_DIR="$T/dev" NIRUCTL_DRM_DIR="$T/drm" NIRUCTL_NO_NOTICES=1
unset DISPLAY
KVM=$XDG_CONFIG_HOME/niruwm/kvm.toml
kvm_keys() { "$CTL" keys --json | python3 -c 'import json,sys; print("\n".join(e["keys"] + "\t" + e["description"] for e in json.load(sys.stdin)["entries"] if (e.get("action") or "").startswith("shell niructl kvm")))'; }

# 1. Nothing set up: no keys, a key press does nothing.
"$CTL" kvm list | grep -q 'No monitor with a KVM switch is set up' || fail 'list without a file'
"$CTL" kvm switch 1 --quiet || fail 'a quiet switch without a file failed'
[ ! -s "$LOG" ] || fail 'ddcutil ran without a file'
[ -z "$(kvm_keys)" ] || fail 'KVM keys without a file'

# 2. Setup on void3 while the monitor shows USB-C, then on othala on DP.
NIRUCTL_HOSTNAME=void3 "$CTL" kvm setup > "$T/out" || fail "setup on void3: $(cat "$T/out")"
grep -q 'Monitor: DELL P3425WE (serial …IAL1) on DP-1' "$T/out" || fail "setup chose: $(cat "$T/out")"
grep -q '0x1b  USB-C' "$T/out" || fail 'capabilities not listed'
grep -q 'Input now: 0x1b (USB-C): this computer, void3' "$T/out" || fail 'current input not read'
grep -q 'Run niructl kvm setup on the other computer' "$T/out" || fail 'no hint for the other computer'
echo 0f > "$T/cur"
NIRUCTL_HOSTNAME=othala "$CTL" kvm setup > "$T/out" || fail "setup on othala: $(cat "$T/out")"
grep -q 'serial = "TESTSERIAL1"' "$KVM" || fail 'serial not saved'
python3 - "$KVM" <<'PY' || fail "kvm.toml: $(cat "$KVM")"
import sys, tomllib
c = tomllib.load(open(sys.argv[1], "rb"))
m = c["monitor"][0]
assert m["manufacturer"] == "DEL" and m["model"] == "DELL P3425WE", m
got = {(i["key"], i["value"], i["host"]) for i in m["input"]}
assert got == {(1, 0x1b, "void3"), (2, 0x0f, "othala")}, got
PY
NIRUCTL_HOSTNAME=othala "$CTL" kvm list > "$T/out"
grep -q 'DELL P3425WE: connected on DP-1' "$T/out" || fail "list: $(cat "$T/out")"
grep -q 'Super+Ctrl+Alt+2.*0x0f.*othala  (this computer)' "$T/out" || fail "list inputs: $(cat "$T/out")"

# 3. The keys are in the cheat sheet while the monitor is connected.
kvm_keys > "$T/keys"
grep -q '^super+ctrl+alt+1	Monitor KVM: switch DELL P3425WE to void3 (USB-C)$' "$T/keys" || fail "sheet: $(cat "$T/keys")"
grep -q '^super+ctrl+alt+2	Monitor KVM: switch DELL P3425WE to othala (DisplayPort 1)$' "$T/keys" || fail "sheet: $(cat "$T/keys")"
"$CTL" keys | grep -q '^super+alt+1	scratchpad 1$' || fail 'the scratchpad key went away'

# 4. Switch by key and by host name; --noverify because the screen leaves.
: > "$LOG"
"$CTL" kvm switch 1 > "$T/out" || fail "switch 1: $(cat "$T/out")"
grep -q -- '--bus 6 --noverify setvcp 60 0x1b' "$LOG" || fail "setvcp: $(cat "$LOG")"
[ "$(cat "$T/cur")" = 1b ] || fail 'the input did not change'
"$CTL" kvm switch othala --quiet > "$T/out"
[ "$(cat "$T/cur")" = 0f ] || fail 'switch by host name'
[ ! -s "$T/out" ] || fail '--quiet printed something'
"$CTL" kvm switch 7 > /dev/null 2>&1 && fail 'an unknown input switched'

# 5. Monitor gone: the keys do nothing and leave the sheet.
echo disconnected > "$T/drm/card1-DP-1/status"
echo connected > "$T/drm/card1-HDMI-A-1/status"
: > "$LOG"
"$CTL" kvm switch 1 --quiet || fail 'a quiet switch without the monitor failed'
[ ! -s "$LOG" ] || fail "ddcutil ran without the monitor: $(cat "$LOG")"
"$CTL" kvm switch 1 > /dev/null 2>&1 && fail 'a loud switch without the monitor succeeded'
[ -z "$(kvm_keys)" ] || fail "KVM keys in the sheet without the monitor: $(kvm_keys)"
"$CTL" kvm list | grep -q 'not connected (its keys do nothing now)' || fail 'list without the monitor'
echo connected > "$T/drm/card1-DP-1/status"
echo disconnected > "$T/drm/card1-HDMI-A-1/status"

# 6. A monitor reporting a value its capabilities lack: the reported value
# wins for that computer, with a note; its key stays.
echo 19 > "$T/cur"
NIRUCTL_HOSTNAME=void3 "$CTL" kvm setup > "$T/out"
grep -q 'the monitor reports 0x19, which its list does not have' "$T/out" || fail "no note: $(cat "$T/out")"
grep -q 'value = 0x19' "$KVM" || fail 'reported value not used'
[ -f "$KVM.bak" ] || [ -f "${KVM%.toml}.toml.bak" ] || fail 'no backup of the old file'
# --input writes another computer by hand; --dry-run writes nothing.
cp "$KVM" "$T/before"
NIRUCTL_HOSTNAME=void3 "$CTL" kvm setup --input 3=0x11:studio:HDMI --dry-run > "$T/out"
cmp -s "$KVM" "$T/before" || fail '--dry-run changed the file'
grep -q 'label = "HDMI"' "$T/out" || fail '--dry-run did not print the file'

# 7. Own modifiers replace the default key on the same keys; a broken file
# is no keys and a clear error.
sed -i 's/^modifiers = .*/modifiers = "super+alt"/' "$KVM"
kvm_keys | grep -q '^super+alt+2	Monitor KVM' || fail 'modifiers not used'
"$CTL" keys | grep -q '^super+alt+2	scratchpad 2$' && fail 'the default on the same key stayed'
echo 'colour = 1' >> "$KVM"
"$CTL" kvm list > "$T/out" 2>&1 && fail 'a broken kvm.toml was accepted'
[ -z "$(kvm_keys 2>/dev/null)" ] || fail 'keys from a broken file'
"$CTL" kvm switch 1 --quiet 2>/dev/null || fail 'a quiet switch with a broken file failed'

# 8. Without ddcutil access: a reason, not a hang.
rm -f "$T/dev/i2c-6"
cp "$T/before" "$KVM"
NIRUCTL_HOSTNAME=void3 "$CTL" kvm setup > "$T/out" 2>&1 && fail 'setup without DDC access'
grep -q 'nirux extras install ddc' "$T/out" || fail "no hint: $(cat "$T/out")"
echo 'kvm: ok'
