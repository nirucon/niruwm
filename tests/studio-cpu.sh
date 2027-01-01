#!/bin/sh
# 0.60: studio mode runs the CPU at full speed ([studio] cpu_performance)
# on a fake /sys/devices/system/cpu: the energy preference goes to
# performance with `studio on` and comes back exactly with `studio off`,
# at a session daemon's start after a crash, and when the key is turned
# off while studio mode is on; a value changed meanwhile is left.
#
# Usage: sh tests/studio-cpu.sh /absolute/path/to/niructl
# Needs Xvfb and xprop (a private display, STUDIO_TEST_DISPLAY, default
# :95); without them it is not run.
set -eu
BIN=${1:?usage: studio-cpu.sh /absolute/path/to/niructl}
D=${STUDIO_TEST_DISPLAY:-:95}
command -v Xvfb >/dev/null 2>&1 && command -v xprop >/dev/null 2>&1 \
  || { echo 'studio-cpu: not-run (Xvfb or xprop absent)'; exit 0; }
T=$(mktemp -d)
XPID=""; DAEMON=""
cleanup() {
  [ -z "$DAEMON" ] || kill "$DAEMON" 2>/dev/null || :
  [ -z "$XPID" ] || kill "$XPID" 2>/dev/null || :
  rm -rf "$T"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL $*"; echo '--- daemon log'; cat "$T/daemon.log" 2>/dev/null || :; exit 1; }

export HOME=$T/home XDG_RUNTIME_DIR=$T/run XDG_CONFIG_HOME=$T/config XDG_STATE_HOME=$T/state
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/niruwm"
chmod 700 "$XDG_RUNTIME_DIR"
cat > "$XDG_CONFIG_HOME/niruwm/config.toml" <<'CFG'
[studio]
idle = false
dnd = false
compositor = false
power_profile = ""
xrun_watch = false
auto_enable = false
pipewire_quantum = 0
shield = false
cpu_performance = true

[battery]
auto_profile = false
frugal = false
CFG
# othala: intel_pstate, 4 CPUs (the test's), powersave/balance_performance.
S=$T/sys
mkdir -p "$S"
echo 0-3 > "$S/online"
for n in 0 1 2 3; do
  mkdir -p "$S/cpu$n/cpufreq"
  echo powersave > "$S/cpu$n/cpufreq/scaling_governor"
  echo 'performance powersave' > "$S/cpu$n/cpufreq/scaling_available_governors"
  echo balance_performance > "$S/cpu$n/cpufreq/energy_performance_preference"
done
export NIRUWM_CPUPERF_SYS=$S NIRUWM_CPUPERF_STATE=$T/cpu.state
# No real processes are shielded either way.
export NIRUWM_SHIELD_ONLY_UNDER=$$ NIRUWM_SHIELD_STATE=$T/shield.state
epp() { cat "$S/cpu$1/cpufreq/energy_performance_preference"; }
all_epp() { for n in 0 1 2 3; do [ "$(epp $n)" = "$1" ] || fail "$2: cpu$n is $(epp $n), not $1"; done; }

Xvfb "$D" -screen 0 800x600x24 -nolisten tcp -noreset >/dev/null 2>&1 & XPID=$!
export DISPLAY=$D
i=0
until xprop -root >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -gt 100 ] && fail 'Xvfb did not start'; sleep 0.1; done
xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO off
until_true() {
  i=0
  until eval "$1"; do
    i=$((i + 1)); [ "$i" -gt 150 ] && fail "waited for: $2"
    sleep 0.1
  done
}

"$BIN" studio on > "$T/on" 2>&1 || fail "studio on: $(cat "$T/on")"
all_epp performance 'studio on'
grep -q 'CPU: energy preference performance on 4 CPUs (was balance_performance)' "$T/on" \
  || fail "studio on does not say: $(cat "$T/on")"
"$BIN" studio status > "$T/st" 2>&1
grep -q 'CPU: energy preference performance' "$T/st" || fail "status does not say: $(cat "$T/st")"
"$BIN" studio off > "$T/off" 2>&1 || fail "studio off: $(cat "$T/off")"
all_epp balance_performance 'studio off'
grep -q 'balance_performance again on 4 CPUs' "$T/off" || fail "studio off does not say: $(cat "$T/off")"
[ ! -e "$T/cpu.state" ] || fail 'a state file stayed'
echo 'PASS: studio on sets performance, studio off puts back exactly'

# Changed meanwhile (power-profiles-daemon): left as it is.
"$BIN" studio on > /dev/null 2>&1
echo power > "$S/cpu2/cpufreq/energy_performance_preference"
"$BIN" studio off > "$T/off" 2>&1
[ "$(epp 2)" = power ] || fail 'a value changed meanwhile was overwritten'
[ "$(epp 0)" = balance_performance ] || fail 'cpu0 not back'
grep -q '1 CPUs changed meanwhile' "$T/off" || fail "off does not say: $(cat "$T/off")"
echo balance_performance > "$S/cpu2/cpufreq/energy_performance_preference"
echo 'PASS: a value changed meanwhile is left alone'

# A crash: studio mode goes off without niructl; a new daemon puts back.
"$BIN" studio on > /dev/null 2>&1
all_epp performance 'second on'
xprop -root -f _NIRUWM_STUDIO 8u -set _NIRUWM_STUDIO off
"$BIN" session --quiet --no-sleep-lock --only studio > "$T/daemon.log" 2>&1 & DAEMON=$!
until_true "[ ! -e '$T/cpu.state' ]" 'the new daemon to put the CPU back'
all_epp balance_performance 'daemon start'
grep -q 'left from before: CPU' "$T/daemon.log" || fail 'no log line for the leftover'
echo 'PASS: a CPU left at performance by a crash is put back when a session daemon starts'

# The key turned off while studio mode is on: put back at once.
"$BIN" studio on > /dev/null 2>&1
all_epp performance 'third on'
until_true "grep -q 'studio' '$T/daemon.log'" 'the daemon log'
sleep 0.5
sed -i 's/^cpu_performance = true/cpu_performance = false/' "$XDG_CONFIG_HOME/niruwm/config.toml"
until_true "[ \"\$(epp 0)\" = balance_performance ]" 'cpu_performance = false to put the CPU back'
all_epp balance_performance 'key off'
"$BIN" studio off > /dev/null 2>&1
echo 'PASS: turning cpu_performance off while on puts the CPU back'

# cpu_performance = false: studio mode leaves the CPU alone.
"$BIN" studio on > /dev/null 2>&1
all_epp balance_performance 'cpu_performance = false'
[ ! -e "$T/cpu.state" ] || fail 'cpu_performance = false wrote a state'
"$BIN" studio off > /dev/null 2>&1
echo 'PASS: cpu_performance = false changes nothing'
echo 'studio-cpu: all passed'
