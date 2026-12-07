#!/usr/bin/env python3
"""Drive a tests/vm-sleep guest through real suspends and a hibernation.

    run.py IMAGEDIR WORKDIR debian|void [--no-hibernate]

The guest (build.sh) boots in QEMU/KVM (i440fx with S3, SeaBIOS, the guest's
own kernel and initrd), auto-logs in `nt` on tty1 into Xorg with
niruwm-session, and gives root a shell on a virtio console. This script
types `nirutest` commands there, puts the guest to sleep through logind or
elogind, lets the guest's RTC alarm wake it, and checks the kernel log:

1. `niructl lock --reason suspend` returned success, and the lock marker
   named a mapped window, before the kernel's "PM: suspend entry";
2. NIRU's delay inhibitor is held again within 2 s of the wake;
3. a second suspend does the same, and so does Manager.Suspend over D-Bus;
4. a failing locker gives the critical notice and does not hold the sleep;
5. (Void) zzz, which bypasses elogind, is reported; with NIRUX's
   /etc/zzz.d/suspend hook (NIRUTEST_ZZZ_HOOK=FILE) zzz and zzz -Z must lock
   first like the rest;
6. hibernation (swap disk, resume=) locks first and resumes.

Exit 0 when every check passes. Screenshots after each wake and the logs
(console.log, serial.log = kernel console) stay in WORKDIR. Nothing on the
host sleeps: only the guest does. QEMU is stopped on exit.
"""
import atexit
import json
import os
import re
import signal
import socket
import subprocess
import sys
import time

imgdir, work, distro = sys.argv[1:4]
hibernate = "--no-hibernate" not in sys.argv
os.makedirs(work, exist_ok=True)
SERIAL = os.path.join(work, "console.sock")  # the root shell on hvc0
KLOG = os.path.join(work, "serial.log")  # the kernel console (ttyS0)
QMP = os.path.join(work, "qmp.sock")
PIDF = os.path.join(work, "qemu.pid")
OVERLAY = os.path.join(work, "root.qcow2")
SWAP = os.path.join(work, "swap.qcow2")
LOG = open(os.path.join(work, "console.log"), "a", buffering=1)
results = []
# systemd 257 moved suspend out of loginctl; elogind keeps it there.
CTL = "systemctl" if distro == "debian" else "loginctl"
SUSPEND, HIBERNATE = f"{CTL} suspend", f"{CTL} hibernate"
# NIRUX's zzz hook (nirux: zzz_lock_hook), installed in a Void guest when set.
ZZZ_HOOK = os.environ.get("NIRUTEST_ZZZ_HOOK", "")


def check(ok, what):
    results.append((bool(ok), what))
    print(f"{'PASS' if ok else 'FAIL'}: [{distro}] {what}", flush=True)


# i440fx: on q35 (QEMU 10.0) every S3 after the first returned within a few
# milliseconds ("Could not disable RealTimeClock events"), even a bare
# `rtcwake -m mem`; on pc each one sleeps until its alarm.
MACHINE = os.environ.get("NIRUTEST_MACHINE", "pc")
ROOT = "LABEL=nirutest"
SWAPDEV = "/dev/disk/by-id/ata-QEMU_HARDDISK_nirutestswap"


def disks():
    return ["-drive", f"file={OVERLAY},format=qcow2,if=none,id=root",
            "-device", "ide-hd,drive=root,bus=ide.0,serial=nirutestroot",
            "-drive", f"file={SWAP},format=qcow2,if=none,id=swap",
            "-device", "ide-hd,drive=swap,bus=ide.1,serial=nirutestswap"]


def qemu_cmd():
    return [
        "qemu-system-x86_64", "-machine", f"{MACHINE},accel=kvm", "-cpu", "host", "-smp", "2", "-m", "2048",
        "-global", "ICH9-LPC.disable_s3=0" if MACHINE == "q35" else "PIIX4_PM.disable_s3=0",
        "-kernel", os.path.join(imgdir, "vmlinuz"), "-initrd", os.path.join(imgdir, "initrd"),
        # No no_console_suspend: with it the kernel always switches VTs
        # before sleeping, and systemd 256+ has frozen Xorg (user.slice) by
        # then, so the switch never completes.
        "-append", f"root={ROOT} rw console=tty0 console=ttyS0,115200 mem_sleep_default=deep "
                   f"resume={SWAPDEV} loglevel=4 printk.devkmsg=on " + os.environ.get("NIRUTEST_APPEND", ""),
        *disks(),
        "-device", os.environ.get("NIRUTEST_VGA", "VGA,edid=on,xres=1280,yres=800"), "-nic", "none",
        "-qmp", f"unix:{QMP},server=on,wait=off",
        "-chardev", f"file,id=klog,path={KLOG},append=on", "-serial", "chardev:klog",
        "-device", "virtio-serial-pci", "-chardev", f"socket,id=con,path={SERIAL},server=on,wait=off",
        "-device", "virtconsole,chardev=con",
        "-display", "none", "-daemonize", "-pidfile", PIDF,
    ]


def qemu_kill():
    try:
        os.kill(int(open(PIDF).read()), 15)
    except (OSError, ValueError):
        pass


atexit.register(qemu_kill)
signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
signal.signal(signal.SIGHUP, lambda *_: sys.exit(1))


def qemu_alive():
    try:
        os.kill(int(open(PIDF).read()), 0)
        return True
    except (OSError, ValueError):
        return False


class Serial:
    def __init__(self):
        for _ in range(100):
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(SERIAL)
                break
            except OSError:
                time.sleep(0.2)
        self.s.settimeout(0.5)
        self.buf = ""

    def pump(self):
        try:
            data = self.s.recv(65536)
        except socket.timeout:
            return
        if data:
            text = data.decode("utf-8", "replace")
            LOG.write(text)
            self.buf += text

    def wait(self, pattern, limit):
        rx = re.compile(pattern)
        end = time.time() + limit
        while time.time() < end:
            m = rx.search(self.buf)
            if m:
                seen, self.buf = self.buf[:m.end()], self.buf[m.end():]
                return m, seen
            self.pump()
        raise TimeoutError(f"no /{pattern}/ within {limit} s")

    def run(self, cmd, limit=60):
        """Run a shell command; returns (rc, output)."""
        self.buf = ""
        self.s.sendall((cmd + "; echo NIRUTEST-RC=$((0+$?))\n").encode())
        m, seen = self.wait(r"NIRUTEST-RC=(\d+)", limit)
        out = seen[: m.start()]
        print("\n".join("    " + line for line in out.strip().splitlines()), flush=True)
        return int(m.group(1)), out


class Qmp:
    def __init__(self):
        for _ in range(100):
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(QMP)
                break
            except OSError:
                time.sleep(0.2)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.cmd("qmp_capabilities")

    def cmd(self, name, **args):
        self.f.write(json.dumps({"execute": name, "arguments": args} if args else {"execute": name}) + "\n")
        self.f.flush()
        while True:
            line = self.f.readline()
            if not line:
                raise EOFError("QMP closed")
            msg = json.loads(line)
            if "return" in msg or "error" in msg:
                return msg

    def status(self):
        return self.cmd("query-status").get("return", {}).get("status")


def boot():
    subprocess.run(qemu_cmd(), check=True)
    ser, qmp = Serial(), Qmp()
    ser.wait(r"nirutest# ", 240)
    time.sleep(1)
    ser.run("stty -echo; dmesg -n 1")
    # Causal proof of the order: the session daemon closes its inhibitor
    # only after `niructl lock` has returned, so a line written by niructl's
    # caller-visible exit lands in the kernel log before logind can let the
    # kernel suspend. A thin wrapper writes it; the program is unchanged.
    ser.run("[ -e /usr/local/bin/niructl.real ] || { mv /usr/local/bin/niructl /usr/local/bin/niructl.real && "
            "printf '%s\\n' '#!/bin/sh' 'if [ \"$1\" = lock ]; then /usr/local/bin/niructl.real \"$@\"; rc=$?; "
            "echo \"NIRUTEST niructl-lock-exit $rc\" > /dev/kmsg; exit $rc; fi' "
            "'exec /usr/local/bin/niructl.real \"$@\"' > /usr/local/bin/niructl && chmod 755 /usr/local/bin/niructl; }; "
            "chmod 0622 /dev/kmsg; cat /usr/local/bin/niructl")
    # The helper from this checkout, so a change needs no image rebuild.
    import base64
    helper = base64.encodebytes(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "nirutest"), "rb").read()).decode()
    ser.run("base64 -d > /usr/local/sbin/nirutest <<'NIRUTEST_EOF'\n" + helper + "NIRUTEST_EOF\nchmod 755 /usr/local/sbin/nirutest")
    if ZZZ_HOOK and distro == "void":
        hook = base64.encodebytes(open(ZZZ_HOOK, "rb").read()).decode()
        ser.run("mkdir -p /etc/zzz.d/suspend && base64 -d > /etc/zzz.d/suspend/50-nirux-lock <<'NIRUTEST_EOF'\n"
                + hook + "NIRUTEST_EOF\nchmod 755 /etc/zzz.d/suspend/50-nirux-lock")
    return ser, qmp


def field(out, key):
    m = re.search(rf"\b{key}=(\S+)", out)
    return m.group(1) if m else None


def sleep_cycle(ser, qmp, n, how, kind="suspend", alarm=6):
    """Suspend the guest with HOW; the guest's RTC alarm wakes it.

    QMP system_wakeup is only the fallback: QEMU reports that wake as a
    power button press (PWRBTN_STS), which made the next suspend of the
    guest return at once.
    """
    ser.run(f"nirutest arm {n}; rtcwake -m no -s {alarm} >/dev/null")
    t0 = time.time()
    ser.s.sendall((how + "\n").encode())
    while qmp.status() != "suspended":
        if time.time() - t0 > 40:
            check(False, f"cycle {n} ({how}): the guest did not reach S3 within 40 s")
            try:
                ser.run("dmesg | tail -n 30; tail -n 15 /home/nt/.local/state/niruwm/session.log; "
                        "ps -eo pid,stat,wchan:24,cmd | grep -E 'sleep|niru|Xorg' | grep -v grep", 20)
            except TimeoutError:
                print("  the guest shell does not answer either", flush=True)
            return None
        time.sleep(0.01)
    asleep = time.time() - t0
    print(f"  cycle {n}: guest suspended {asleep:.2f} s after `{how}`", flush=True)
    t1 = time.time()
    while qmp.status() == "suspended":
        if time.time() - t1 > alarm + 15:
            print(f"  cycle {n}: the RTC alarm did not wake the guest; QMP system_wakeup", flush=True)
            qmp.cmd("system_wakeup")
        time.sleep(0.05)
    print(f"  cycle {n}: guest woke after {time.time() - t1:.1f} s in S3", flush=True)
    time.sleep(2)
    qmp.cmd("screendump", filename=os.path.join(work, f"{distro}-cycle{n}-after-wake.png"), format="png")
    rc, out = ser.run(f"nirutest report {n} {kind}", 60)
    return asleep, out


def judge_locked(n, how, out, reinhibit=True):
    ready, entry, mapped = field(out, "lock_ready"), field(out, "sleep_entry"), field(out, "map")
    done, rc = field(out, "lock_exit"), field(out, "lock_rc")
    ok = (done not in (None, "none") and rc == "0" and entry not in (None, "none")
          and float(done) < float(entry))
    margin = re.search(r"NIRUTEST-MARGIN (-?\d+) ms", out)
    check(ok, f"cycle {n} ({how}): `niructl lock --reason suspend` succeeded at {done} s, "
              f"before the kernel's sleep entry at {entry} s"
              + (f" (margin {margin.group(1)} ms)" if margin else ""))
    check(ready not in (None, "none"), f"cycle {n}: the lock marker named a window ({ready} s)")
    check(mapped == "IsViewable", f"cycle {n}: the lock window was mapped (Map State {mapped})")
    count = field(out, "count")
    check(count == "1", f"cycle {n}: one NIRU delay inhibitor after the wake (found {count})")
    if reinhibit:
        judge_reinhibit(n, out)


def judge_reinhibit(n, out):
    """The next sleep is guarded again soon after the wake (0.40.0 took
    5 s after an elogind wake)."""
    m = re.search(r"NIRUTEST-REINHIBIT (-?\d+) ms", out)
    if m is None and "NIRUTEST-NEVER-RELEASED" in out and field(out, "count") == "1":
        # A failed lock: logind slept after its delay while the old
        # inhibitor was still open, and a new one was there before it closed.
        check(True, f"cycle {n}: a NIRU inhibitor was held without a gap")
        return
    ms = int(m.group(1)) if m else None
    check(ms is not None and ms < 2000,
          f"cycle {n}: the inhibitor is held again {ms} ms after the wake (limit 2000 ms)")


def hibernate_cycle(ser, qmp, n, how, what=None):
    """Hibernate with HOW, start the machine again, judge the lock."""
    ser.run(f"nirutest arm {n}")
    t0 = time.time()
    ser.s.sendall((how + "\n").encode())
    while qemu_alive():
        if time.time() - t0 > 120:
            check(False, f"hibernate ({how}): QEMU did not power off within 120 s")
            return None, None
        time.sleep(0.2)
    print(f"  hibernate ({how}): powered off after {time.time() - t0:.1f} s", flush=True)
    subprocess.run(qemu_cmd(), check=True)
    ser, qmp = Serial(), Qmp()
    time.sleep(5)
    for _ in range(60):
        ser.s.sendall(b"\n")
        try:
            ser.wait(r"nirutest# |NIRUTEST-RC|\$ ", 2)
            break
        except TimeoutError:
            pass
    qmp.cmd("screendump", filename=os.path.join(work, f"{distro}-hibernate{n}-after-resume.png"), format="png")
    rc, out = ser.run(f"nirutest report {n} hibernate", 60)
    # The kernel clock restarts with the resumed image, so the time to the
    # new inhibitor is not measured here; it must be held again.
    judge_locked(n, what or how, out, reinhibit=False)
    return ser, qmp


def main():
    for f in ("root.img", "vmlinuz", "initrd"):
        if not os.path.exists(os.path.join(imgdir, f)):
            sys.exit(f"missing {imgdir}/{f}: run build.sh first")
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", os.path.join(imgdir, "root.img"),
                    "-F", "raw", OVERLAY], check=True)
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", SWAP, "3G"], check=True)
    ser, qmp = boot()
    try:
        rc, out = ser.run("nirutest ready 240", 300)
        check(rc == 0, f"session up, inhibitor held: {out.strip().splitlines()[-1] if out.strip() else ''}")
        if rc != 0:
            return
        ser.run("cat /etc/os-release | head -2; uname -r; cat /sys/power/mem_sleep; "
                "/usr/local/bin/niruwm-session --version; niructl --version 2>/dev/null | head -1")
        ser.run("su nt -c 'XDG_RUNTIME_DIR=/run/user/$(id -u) DISPLAY=:0 niructl session status' 2>&1 | head -12")

        # 1 and 2: two suspends through the login manager.
        for n in (1, 2):
            r = sleep_cycle(ser, qmp, n, SUSPEND)
            if r:
                judge_locked(n, SUSPEND, r[1])
            ser.run("nirutest unlock")

        # 3: the locker fails: a critical notice, and the sleep goes on.
        ser.run("nirutest lockfail on")
        r = sleep_cycle(ser, qmp, 3, SUSPEND, alarm=15)
        if r:
            asleep, out = r
            check(field(out, "lock_ready") == "none", "cycle 3: no lock window (locker fails on purpose)")
            check(field(out, "lock_rc") not in (None, "none", "0"),
                  f"cycle 3: `niructl lock` failed (exit {field(out, 'lock_rc')})")
            check(asleep < 12, f"cycle 3: the failed lock did not hold the sleep up ({asleep:.1f} s)")
            check(field(out, "count") == "1", f"cycle 3: inhibitor held again after the wake ({field(out, 'count')})")
            judge_reinhibit(3, out)
            seen = ""
            for _ in range(10):
                rc, seen = ser.run("nirutest notices")
                if "Lock before suspend failed" in seen:
                    break
                time.sleep(1)
            check("Lock before suspend failed" in seen and "byte 2" in seen,
                  "cycle 3: critical notice 'Lock before suspend failed' (urgency 2)")
            rc, log = ser.run("grep -c 'lock failed; external suspend delay is finite' /home/nt/.local/state/niruwm/session.log")
            check(rc == 0, "cycle 3: the failed lock is in the session log")
        ser.run("nirutest lockfail off; nirutest unlock")

        n = 4
        # The same request as a program makes it, straight to logind/elogind.
        r = sleep_cycle(ser, qmp, n, "dbus-send --system --print-reply --dest=org.freedesktop.login1 "
                        "/org/freedesktop/login1 org.freedesktop.login1.Manager.Suspend boolean:false >/dev/null")
        if r:
            judge_locked(n, "Manager.Suspend over D-Bus", r[1])
        ser.run("nirutest unlock")
        n += 1
        if distro == "void":
            # zzz writes /sys/power/state itself; elogind sends no PrepareForSleep.
            # With NIRUX's /etc/zzz.d/suspend hook (NIRUTEST_ZZZ_HOOK) it must
            # lock first; without it the result is only reported.
            r = sleep_cycle(ser, qmp, n, "zzz")
            if r and ZZZ_HOOK:
                judge_locked(n, "zzz with the NIRUX hook", r[1])
            elif r:
                out = r[1]
                done, entry = field(out, "lock_exit"), field(out, "sleep_entry")
                locked = done not in (None, "none") and entry not in (None, "none") and float(done) < float(entry)
                print(f"  NOTE: [void] zzz: locked before sleep = {locked} (zzz bypasses elogind)", flush=True)
                results.append((True, f"zzz observed (locked before sleep: {locked})"))
            ser.run("nirutest unlock")
            n += 1

        if hibernate:
            # The initramfs names the resume device only when it already holds
            # swap at boot; an installed system has it, here it is set now
            # (systemd refuses to hibernate without it).
            ser.run(f"mkswap -q {SWAPDEV} && swapon {SWAPDEV} && "
                    f"lsblk -dno MAJ:MIN $(readlink -f {SWAPDEV}) | tr -d ' ' > /sys/power/resume && "
                    "cat /sys/power/resume /sys/power/disk")
            ser, qmp = hibernate_cycle(ser, qmp, n, HIBERNATE)
            if ser and distro == "void" and ZZZ_HOOK:
                ser.run("nirutest unlock")
                ser, qmp = hibernate_cycle(ser, qmp, n + 1, "zzz -Z", "zzz -Z with the NIRUX hook")
    finally:
        try:
            ser.run("tail -n 40 /home/nt/.local/state/niruwm/session.log > /dev/null; true", 10)
        except Exception:
            pass
        qemu_kill()


try:
    main()
except (TimeoutError, EOFError) as e:
    check(False, f"driver: {e}")
failed = [w for ok, w in results if not ok]
print(f"== [{distro}] {len(results) - len(failed)} passed, {len(failed)} failed", flush=True)
sys.exit(1 if failed or not results else 0)
