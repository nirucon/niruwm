# Changelog

Earlier versions are described in their release notes and commit messages.

## Unreleased (p4-session)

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
