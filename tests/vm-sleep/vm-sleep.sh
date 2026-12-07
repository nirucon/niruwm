#!/bin/sh
# Lock before sleep on real login managers: QEMU/KVM guests with Debian 13
# (systemd-logind) and Void (elogind), Xorg and niruwm-session from the
# release assets, put to sleep for real (S3, and S4 through a swap disk).
# Only the guests sleep; nothing on the host is suspended.
#
#   sh tests/vm-sleep/vm-sleep.sh [--rebuild] [debian] [void]
#
# Checks per guest (run.py): the lock window is ready and mapped before the
# kernel's "PM: suspend entry"; NIRU's delay inhibitor is held again within
# 2 s of the wake; a second suspend does the same; a failing locker gives
# the critical notice "Lock before suspend failed" and does not hold the
# sleep up; the same through Manager.Suspend over D-Bus; hibernation locks
# first and resumes. On Void, `zzz` (which bypasses elogind) is reported;
# NIRUTEST_ZZZ_HOOK=FILE installs NIRUX's /etc/zzz.d/suspend hook (nirux:
# zzz_lock_hook) and then zzz and zzz -Z must lock first too.
#
# Needs: docker (the user in the docker group), qemu-system-x86_64 with KVM,
# qemu-img, e2fsprogs 1.47.1 or later, python3, curl. No root.
# Images (about 3 GB for both, sparse) are kept in NIRUTEST_IMAGES
# (default /var/tmp/niruwm-vm-sleep) and reused; --rebuild makes them again
# (for new release assets). Versions and a local build: see build.sh
# (NIRUWM_VERSION, NIRUTEST_BIN_DIR, ...). Logs, screenshots after each
# wake and the kernel log stay in $NIRUTEST_IMAGES/run-DISTRO.
# Remove everything with: rm -rf "$NIRUTEST_IMAGES"
set -eu
HERE=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
IMAGES=${NIRUTEST_IMAGES:-/var/tmp/niruwm-vm-sleep}
REBUILD=0
DISTROS=""
for a in "$@"; do
  case "$a" in
    --rebuild) REBUILD=1 ;;
    debian|void) DISTROS="$DISTROS $a" ;;
    *) echo "usage: vm-sleep.sh [--rebuild] [debian] [void]" >&2; exit 2 ;;
  esac
done
[ -n "$DISTROS" ] || DISTROS="debian void"
[ -w /dev/kvm ] || { echo 'vm-sleep: not-run (no /dev/kvm)'; exit 0; }
for t in docker qemu-system-x86_64 qemu-img mkfs.ext4 python3 curl; do
  command -v "$t" >/dev/null 2>&1 || { echo "vm-sleep: not-run ($t missing)"; exit 0; }
done
mkdir -p "$IMAGES"
rc=0
for d in $DISTROS; do
  if [ "$REBUILD" = 1 ] || [ ! -f "$IMAGES/$d/root.img" ]; then
    sh "$HERE/build.sh" "$d" "$IMAGES/$d" || { echo "FAIL: [$d] image build"; rc=1; continue; }
  fi
  echo "== $d: $(cat "$IMAGES/$d/IMAGE")"
  rm -rf "$IMAGES/run-$d"
  timeout 1200 python3 "$HERE/run.py" "$IMAGES/$d" "$IMAGES/run-$d" "$d" > "$IMAGES/run-$d.out" 2>&1 || rc=1
  grep -a -E '^(PASS|FAIL|==)|NOTE' "$IMAGES/run-$d.out" || :
done
exit "$rc"
