#!/bin/sh
# Runs as root inside a container of the distribution (tests/vm-sleep/build.sh)
# and turns it into a bootable test guest: the distribution's kernel, its
# login manager (systemd-logind or elogind), Xorg started from tty1 by an
# auto-login user `nt` running niruwm-session, and a root shell on the
# virtio console (hvc0) for the test driver. The kernel log goes to the
# serial line. (A shell on the 8250 serial line stalled its output after an
# S3 resume in QEMU until the next input byte arrived.)
#
#   guest-setup.sh debian|void /w
#
# /w holds this directory's files and bin/ with the NIRU binaries to install
# (fetched and checked by build.sh).
set -eu
DISTRO=$1
W=$2
export DEBIAN_FRONTEND=noninteractive

case "$DISTRO" in
  debian)
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends \
      systemd systemd-sysv linux-image-amd64 initramfs-tools zstd \
      dbus dbus-user-session libpam-systemd polkitd \
      xserver-xorg-core xserver-xorg-legacy xinit x11-xserver-utils x11-utils \
      libnotify-bin dbus-bin procps psmisc kmod util-linux login passwd \
      fonts-dejavu-core >/dev/null
    # Xorg on the VT from an auto-login shell (rootless through logind would
    # also work; the wrapper keeps it independent of the VGA driver).
    printf 'allowed_users=anybody\nneeds_root_rights=yes\n' > /etc/X11/Xwrapper.config
    mkdir -p /etc/systemd/system/getty@tty1.service.d /etc/systemd/system/serial-getty@hvc0.service.d
    printf '[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin nt --noclear %%I $TERM\n' \
      > /etc/systemd/system/getty@tty1.service.d/autologin.conf
    # The driver's shell is not a login session (no logind session, not in
    # user.slice): systemd freezes user sessions while the machine sleeps.
    printf '[Service]\nExecStart=\nExecStart=-/sbin/agetty -n -l /bin/bash -o --login --keep-baud 115200 %%I vt220\n' \
      > /etc/systemd/system/serial-getty@hvc0.service.d/shell.conf
    systemctl enable serial-getty@hvc0.service >/dev/null 2>&1 || :
    systemctl mask serial-getty@ttyS0.service >/dev/null 2>&1 || :
    for u in apt-daily.timer apt-daily-upgrade.timer e2scrub_all.timer fstrim.timer systemd-timesyncd.service; do
      systemctl mask "$u" >/dev/null 2>&1 || :
    done
    INHIBIT_CONF=/etc/systemd/logind.conf.d
    useradd -m -s /bin/bash -G video,audio,input nt
    PAM_SRC=pam-debian
    ;;
  void)
    mkdir -p /etc/dracut.conf.d
    printf 'hostonly="no"\nadd_drivers+=" virtio_blk virtio_pci ext4 "\ncompress="zstd"\n' > /etc/dracut.conf.d/vm.conf
    xbps-install -Syu xbps >/dev/null
    xbps-install -Syu >/dev/null
    xbps-install -y linux dracut zstd elogind dbus polkit xorg-minimal xinit xprop \
      xwininfo xsetroot libnotify procps-ng psmisc kmod util-linux bash dejavu-fonts-ttf >/dev/null
    k=$(ls /usr/lib/modules | sort -V | tail -1)
    xbps-reconfigure -f "linux${k%.*}" >/dev/null 2>&1 || dracut -f --kver "$k" "/boot/initramfs-$k.img"
    SV=/etc/runit/runsvdir/default
    mkdir -p "$SV"
    # elogind is started by D-Bus activation (a runit service as well would
    # restart every second against the activated one).
    for s in dbus polkitd agetty-tty1 agetty-hvc0; do ln -sf "/etc/sv/$s" "$SV/$s"; done
    # Auto-login: nt on tty1 (Xorg); a root shell (no login session) on the
    # virtio console for the driver.
    sed -i 's/^GETTY_ARGS=.*/GETTY_ARGS="--autologin nt --noclear"/' /etc/sv/agetty-tty1/conf
    grep -q '^GETTY_ARGS=' /etc/sv/agetty-tty1/conf || echo 'GETTY_ARGS="--autologin nt --noclear"' >> /etc/sv/agetty-tty1/conf
    printf 'GETTY_ARGS="-L -n -l /bin/bash -o --login"\nBAUD_RATE=115200\nTERM_NAME=vt220\n' > /etc/sv/agetty-hvc0/conf
    INHIBIT_CONF=/etc/elogind/logind.conf.d
    useradd -m -s /bin/bash -G video,audio,input nt
    PAM_SRC=pam-void
    ;;
  *) echo "unknown distro $DISTRO" >&2; exit 2 ;;
esac

passwd -d root >/dev/null
usermod -s /bin/bash root
printf 'nt:nirutest\n' | chpasswd
printf 'nirutest-%s\n' "$DISTRO" > /etc/hostname
printf '127.0.0.1 localhost\n127.0.1.1 nirutest-%s\n' "$DISTRO" > /etc/hosts
printf 'LABEL=nirutest / ext4 rw,relatime 0 1\n' > /etc/fstab
: > /etc/resolv.conf

# The NIRU programs (release assets, or a local build for a regression test).
install -m 755 "$W"/bin/* /usr/local/bin/
# NIRULOCK reads its PAM service; the release ships one per distribution.
if [ -f "$W/pam/$PAM_SRC" ]; then install -m 644 "$W/pam/$PAM_SRC" /etc/pam.d/nirulock; fi
# A test switch makes the locker fail (the failed-lock case): the real
# NIRULOCK moves aside and a wrapper starts it unless /run/nirutest-lockfail
# exists.
mv /usr/local/bin/nirulock /usr/local/bin/nirulock.real
cat > /usr/local/bin/nirulock <<'EOF'
#!/bin/sh
[ ! -e /run/nirutest-lockfail ] || { echo 'nirulock: failing on purpose (nirutest)' >&2; exit 1; }
exec /usr/local/bin/nirulock.real "$@"
EOF
chmod 755 /usr/local/bin/nirulock

# The default delay the login manager grants (5 s on both); stated here so
# the test measures against a known limit.
mkdir -p "$INHIBIT_CONF"
printf '[Login]\nInhibitDelayMaxSec=5\nHandleLidSwitch=ignore\nHandlePowerKey=ignore\n' > "$INHIBIT_CONF/nirutest.conf"

# The session of `nt`: Xorg on tty1, niruwm-session in it.
H=/home/nt
cat > "$H/.bash_profile" <<'EOF'
if [ "$(tty)" = /dev/tty1 ] && [ -z "${DISPLAY:-}" ]; then
  exec startx -- :0 vt1 -nolisten tcp >"$HOME/.xorg-start.log" 2>&1
fi
EOF
printf '#!/bin/sh\nexec niruwm-session\n' > "$H/.xinitrc"
chmod 755 "$H/.xinitrc"
mkdir -p "$H/.config/niru"
chown -R nt:nt "$H"

install -m 755 "$W/nirutest" /usr/local/sbin/nirutest
# The serial shell needs no fancy prompt; a plain one is easy to match.
printf 'PS1="nirutest# "\nexport PS1\n' > /root/.bashrc
printf '. /root/.bashrc\n' > /root/.bash_profile
rm -f /.dockerenv
echo "guest-setup: $DISTRO done"
