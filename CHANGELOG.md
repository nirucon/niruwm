# Changelog

Earlier versions are described in their release notes and commit messages.

## Unreleased (p6-core)

- **Automatic rollback hooks for NIRUX** (session script 0.32.0). When
  `nirux-core` is installed (NIRUX 0.12.431 or later), the session counts
  every login early with `nirux-core session begin` and marks it healthy
  with `nirux-core session ok` once NIRUWM has run for `SESSION_OK_AFTER`
  seconds (30 by default, settable in `session.conf`) or was quit or logged
  out on purpose. When two logins in a row never got that far, NIRUX goes
  back to the previous program generation (with the configuration from
  before that update) before the third one starts, and the session then
  starts from the restored generation's script. Without `nirux-core` the
  session behaves exactly as before; NIRUX without this session script
  never rolls back on its own.

## 0.40.0 (2026-12-07)

Bundles NIRUBAR 0.37.0.

- **One NIRUBAR for every screen.** With NIRUBAR 0.37.0 or later the window
  manager starts one `nirubar --all-monitors` process, which follows
  monitor changes in place, so a hotplug no longer restarts the bar. An
  older NIRUBAR still gets one process per screen, and NIRUBAR 0.37.0
  still accepts the per-screen form from an older NIRUWM.
- **Screens from RandR 1.5 monitors.** Mirrored outputs are one screen and
  an `xrandr --setmonitor` split gives two. A server without RandR 1.5 is
  read from its CRTCs as before. `_NIRUWM_MONITORS` gains a ninth field
  (screen height); readers of the first eight are unaffected.
- **NIRUX state through the nirux-ipc 0.2.0 registry.** Lock readiness,
  studio mode, presenting and idle inhibition use the registry's names and
  formats, interned once per process. Nothing changes on the wire, so this
  release works with older and newer NIRUBAR, NIRULOCK, NIRUNOTIFY and
  NIRULAUNCHER.
- **niructl waits on X events** for the window manager's acknowledgements
  instead of polling every 5 to 20 ms (medians on Xvfb: layout save
  11.9 -> 1.4 ms, swallow 21.9 -> 1.4 ms, reload 11.9 -> 5.7 ms, lock until
  the verified lock window 46.8 -> 32.2 ms). `niructl lock` and suspend wait
  for the lock marker's PropertyNotify; `restart-wm --after-unlock` wakes
  on the unlock itself.
- The power profile watcher keeps one X connection for its studio-mode
  check instead of opening one each time.
- **One session daemon, `niructl session`.** It replaces five helpers of
  `niruwm-session`: the night light, power profile, display and place
  watchers and the `dbus-monitor ... PrepareForSleep | grep` lock-before-sleep
  pipeline. One thread waits on kernel uevents, route changes, RandR,
  inotify, timers and logind; nothing is polled. Idle on a laptop fixture
  (60 s): 0.03 wakeups a second, 3.3 MB, 1 process and 1 thread, where the
  old helpers took 1.0 wakeups a second, 26 MB, 9 processes and 9 threads.
  `niructl session status` shows each part. NIRUWM session script 0.31.0.
- **Lock before sleep through a logind delay inhibitor.** The sleep waits
  until the screen is locked; a failed lock is logged and shown as a
  critical notification, and the sleep is not held up. Works with
  systemd-logind and elogind. `START_SLEEP_LOCK=0` still turns it off.
- **Frugal mode on battery** (`[battery] frugal = true`, the default on a
  computer with a battery): no title scroll in the bar, a still screensaver
  and lock scene, no compositor; all of it returns on AC. The session daemon
  sets the root property `_NIRUX_FRUGAL`. `niructl frugal` shows the state.
- **`nirudbus`**: NIRUWM's small synchronous D-Bus client is now its own
  crate in this repository (a workspace member), used by niruidle and
  niructl and by NIRULAUNCHER. It passes file descriptors (logind
  inhibitors).
- The night light sees `config.toml` edits at once (inotify instead of a
  look every 5 seconds) and sleeps until the next change is due. The power
  profile watch looks once a minute instead of every 5 seconds besides the
  uevents.
- `niructl nightlight watch`, `powerprofile watch`, `display watch` and
  `place watch` keep working and run the same code for one part; their lock
  and PID files are the same, so a part never runs twice.
- A restart in place from an older session stops its separate watchers and
  starts the session daemon.
- Tests: `tests/sleep-lock.sh` (a stand-in logind on a private bus) and
  `tests/frugal.sh` (Xvfb, fixture power supply, real picom when installed).
