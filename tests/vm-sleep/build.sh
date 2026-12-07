#!/bin/sh
# Build a test guest for tests/vm-sleep.sh: a Debian 13 (systemd-logind) or
# Void (elogind) root file system made in a container of the distribution,
# with its own kernel, Xorg, and the NIRU programs from the GitHub release
# assets (checked against SHA256SUMS). No root needed: docker and
# mkfs.ext4 -d (e2fsprogs 1.47.1 or later reads the tar with its owners).
#
#   tests/vm-sleep/build.sh debian|void OUTDIR
#
# Versions: NIRUWM_VERSION (0.40.0), NIRULOCK_VERSION (0.38.0),
# NIRUBAR_VERSION (0.37.0), NIRUNOTIFY_VERSION (0.11.0).
# NIRUTEST_BIN_DIR=DIR: programs in DIR replace the downloaded ones (a local
# build, for a regression test of a fix).
# Result in OUTDIR: root.img (sparse, 6 GiB), vmlinuz, initrd.
set -eu
DISTRO=${1:?debian or void}
OUT=${2:?output directory}
HERE=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
NIRUWM_VERSION=${NIRUWM_VERSION:-0.40.0}
NIRULOCK_VERSION=${NIRULOCK_VERSION:-0.38.0}
NIRUBAR_VERSION=${NIRUBAR_VERSION:-0.37.0}
NIRUNOTIFY_VERSION=${NIRUNOTIFY_VERSION:-0.11.0}
case "$DISTRO" in
  debian) IMAGE=debian:trixie ;;
  void) IMAGE=ghcr.io/void-linux/void-glibc-full:latest ;;
  *) echo "unknown distro $DISTRO" >&2; exit 2 ;;
esac
mkdir -p "$OUT"
OUT=$(CDPATH='' cd -- "$OUT" && pwd)
W=$OUT/stage
rm -rf "$W"
mkdir -p "$W/bin" "$W/pam" "$W/dl"
NAME=nirutest-build-$DISTRO-$$
cleanup() { docker rm -f "$NAME" >/dev/null 2>&1 || :; rm -rf "$W"; }
trap cleanup EXIT INT TERM

# fetch REPO VERSION DEST FILE...: release assets, each checked.
fetch() {
  repo=$1 ver=$2 dest=$3; shift 3
  base=https://github.com/nirucon/$repo/releases/download/v$ver
  curl -fsSL -o "$W/dl/$repo.sums" "$base/SHA256SUMS"
  for f in "$@"; do
    curl -fsSL -o "$dest/$f" "$base/$f"
    want=$(awk -v f="$f" '$2 == f || $2 == "*" f { print $1 }' "$W/dl/$repo.sums")
    got=$(sha256sum "$dest/$f" | cut -d' ' -f1)
    [ -n "$want" ] && [ "$want" = "$got" ] || { echo "checksum mismatch: $repo $ver $f" >&2; exit 1; }
  done
  echo "fetched $repo $ver: $*"
}
fetch niruwm "$NIRUWM_VERSION" "$W/bin" niruwm niructl niruwm-session niruidle niruclipboard
fetch nirubar "$NIRUBAR_VERSION" "$W/bin" nirubar
fetch nirulock "$NIRULOCK_VERSION" "$W/bin" nirulock
fetch nirulock "$NIRULOCK_VERSION" "$W/pam" pam-debian pam-void
fetch nirunotify "$NIRUNOTIFY_VERSION" "$W/bin" nirunotify
if [ -n "${NIRUTEST_BIN_DIR:-}" ]; then
  for f in "$NIRUTEST_BIN_DIR"/*; do
    [ -f "$f" ] && [ -x "$f" ] || continue
    cp "$f" "$W/bin/" && echo "local build: $(basename "$f")"
  done
fi
cp "$HERE/guest-setup.sh" "$HERE/nirutest" "$W/"

echo "== $DISTRO: provisioning $IMAGE"
docker pull -q "$IMAGE" >/dev/null
docker run --name "$NAME" --network host -v "$W:/w:ro" "$IMAGE" sh /w/guest-setup.sh "$DISTRO" /w
k=$(docker export "$NAME" | tar -tf - 2>/dev/null | sed -n 's#^boot/\(vmlinuz-[^/]*\)$#\1#p' | sort -V | tail -n1)
[ -n "$k" ] || { echo 'no kernel in the guest' >&2; exit 1; }
ver=${k#vmlinuz-}
docker cp "$NAME:/boot/$k" "$OUT/vmlinuz"
case "$DISTRO" in
  debian) docker cp "$NAME:/boot/initrd.img-$ver" "$OUT/initrd" ;;
  void) docker cp "$NAME:/boot/initramfs-$ver.img" "$OUT/initrd" ;;
esac
echo "kernel $ver"
docker export -o "$W/root.tar" "$NAME"
rm -f "$OUT/root.img"
truncate -s 6G "$OUT/root.img"
mkfs.ext4 -q -F -L nirutest -d "$W/root.tar" "$OUT/root.img"
printf '%s\n' "$DISTRO kernel=$ver niruwm=$NIRUWM_VERSION nirulock=$NIRULOCK_VERSION nirubar=$NIRUBAR_VERSION nirunotify=$NIRUNOTIFY_VERSION local=${NIRUTEST_BIN_DIR:-none} built=$(date -u +%FT%TZ)" > "$OUT/IMAGE"
echo "== $DISTRO: $(cat "$OUT/IMAGE")"
du -sh --apparent-size "$OUT/root.img"; du -sh "$OUT/root.img"
