# Changelog

Earlier versions are described in their release notes and commit messages.

## Unreleased

### Changed

- **Studio mode keeps the animated screensaver off.** While studio mode
  or the real-time shield is on (also the shield applied by hand with
  `niructl studio shield apply`, as `nirudaw perf-gate --shield` does),
  NIRUIDLE never starts NIRUSCREENSAVER: where the screensaver would
  come, the screen is blanked instead (display off, which costs the audio
  nothing), and a screensaver already up ends when studio mode turns on.
  The lock and display-off follow `[idle]` as usual when `[studio] idle =
  false`; with `idle = true` (the default) the whole ladder still waits.
  On studio an animated screensaver during recording tests raised the
  worst blocks (2 to 5 missed blocks at 128 frames for NIRUDAW, 14 to 24
  xruns for REAPER, none without it). `[studio] screensaver = true`
  brings the old screensaver back. Test: `tests/idle-studio.sh`.

## 0.60.0 (2027-01-01)

### Added

- **Studio mode shields the audio programs from the desktop** (`[studio]
  shield = true`, the default). While studio mode is on, every desktop
  program gets nice 10 and its threads leave the audio core (the core
  NIRUDAW runs its audio thread on, with its SMT siblings: CPUs 0 and 6
  on othala, CPU 0 on studio; only on 4 cores or more), and systemd's
  `app.slice` and `background.slice` get CPU weight 20. PipeWire,
  WirePlumber, JACK, NIRUDAW, REAPER, Wine plugin hosts, other DAWs and
  every program with a real-time thread keep their own, so REAPER on
  JACK is covered as well as NIRUDAW. Programs started later are lowered
  by the session daemon within 3 s. Everything is recorded per thread
  and put back exactly when studio mode turns off, at logout, and by a
  session daemon that finds a shield left by a crash. Without systemd
  (Void) only nice and the audio core change. `niructl studio status`
  shows it, `niructl studio shield status|apply|restore` works without a
  display, `[studio] shield_cpus` ("auto", "off" or a list) and
  `shield_exempt` adjust it. Tested by `tests/studio-shield.sh`.
- **Studio mode runs the CPU at full speed** (`[studio] cpu_performance
  = true`, the default). A CPU that clocks down between audio blocks
  makes every block after a pause run long: on othala (intel_pstate,
  powersave with the energy preference balance_performance) the worst
  block at 128 frames went from 139 % to 77 % of the block at
  performance. power-profiles-daemon already does that through
  `power_profile = "performance"`; where the daemon does not run (Void,
  Arch without it) studio mode now sets every CPU's energy preference to
  performance itself, or the performance governor where a CPU has no
  preference, and puts back exactly what it found at studio off, at
  logout, and from a session daemon that finds the state of a crash. A
  value changed by someone else meanwhile is left. Not on battery. The
  files are root's: NIRUX 0.15.96 installs a udev rule that gives the
  audio group write access (no sudo at run time); without it the status
  says so. `niructl studio status` shows it. Tested by the `cpuperf`
  unit tests and `tests/studio-cpu.sh`.
- **Studio mode forces the DAW's project rate while it holds the
  buffer.** A player with a 44.1 kHz file switched PipeWire's graph to
  44.1 kHz (`clock.allowed-rates`), and a 48 kHz NIRUDAW project opened
  after it played its audio clips slower than its MIDI. A program that
  names its rate on `niructl studio buffer` (`NIRUX_BUFFER_RATE`, set by
  NIRUDAW 1.17, or `--rate HZ` by hand for REAPER) now gets
  `clock.force-rate` set to it while it holds the buffer; the rate before
  comes back when it lets go, when its process is gone (the session
  daemon, with the 0.59.1 holder check), at studio off and at logout,
  unless someone changed it meanwhile. A restarted PipeWire gets it
  again. `niructl studio status` names it. Tested by
  `tests/studio-rate.sh`.

### Changed

- `niructl studio reapply`: forces studio mode's buffer and rate again at
  once after PipeWire was restarted by hand (NIRUX `fixaudio` runs it),
  instead of at the session daemon's next look. With studio mode off it
  does nothing.
- ML Studio (WM_CLASS `ml-studio`) is a known DAW: it is in the default
  `[studio] daw_classes`, so its window turns studio mode on and stays
  opaque, the studio shield leaves it alone, and it never counts as a
  meeting.

- NIRUBAR's new `buffer` module joins the default bar modules after
  `xruns`: while studio mode forces the buffer it shows `REC 128` or
  `PLAY 256`, and its panel says who decides it and switches the size
  (`niructl studio buffer toggle`). It needs NIRUBAR 0.50 or later; an
  older bar skips the name with a warning.

### Fixed

- `[bar] wifi` (NIRUBAR's separate Wi-Fi segment, set by NIRUSETTINGS) is
  accepted in the shared file; NIRUWM refused the whole file with "unknown
  field `wifi`".

## 0.59.1

### Fixed

- **A buffer hold outlived the program.** A program that holds studio
  mode's buffer for a recording and is then killed or crashes (NIRUDAW
  1.16.1 hung at quit on studio and was killed) kept the hold: other
  programs' requests were refused until someone released it by hand.
  A program may now name its process (`NIRUX_BUFFER_PID`, NIRUDAW 1.16.2
  does); when that process is gone the session daemon gives studio mode
  its own size back within a few seconds (logged as "nirudaw (process N)
  is gone"), and a request never waits for it. A hold without a process
  id keeps the old rule. Tested by `tests/studio-buffer-holder.sh`.

## 0.59.0

### Added

- **`niructl studio buffer`: a record size and a play size.** While studio
  mode is on, `niructl studio buffer` shows the buffer PipeWire is forced
  to, in frames and milliseconds, who chose it and the two sizes.
  `niructl studio buffer record|play|toggle|FRAMES|release` changes it;
  `[studio] pipewire_quantum` is now the RECORD buffer (the size studio
  mode starts with, as before) and the new `pipewire_quantum_play` (0: the
  same) the PLAY buffer for listening and mixing. The new key action
  `studio_buffer` (unbound; add a `[[keys]]` entry) switches between them,
  for REAPER and other DAWs that cannot ask.
- **A DAW asks for its own buffer.** NIRUDAW 1.16.1 asks studio mode for
  its PLAY buffer, and for its RECORD buffer while a track is armed
  (`niructl studio buffer N --by nirudaw [--recording]`), and lets go at
  quit (studio mode's record size again). Before, studio mode's forced
  quantum beat any buffer chosen in the DAW: NIRUDAW at 256 ran at 128.
  `[studio] daw_buffer = false` keeps `pipewire_quantum` whatever a DAW
  asks. Whoever records wins: while one program holds the buffer for a
  recording, another program's request is refused with a line that says
  who holds it ("held: the buffer stays at 128 frames: NIRUDAW records");
  by hand, and `--force`, always win. `studio status` names who chose the
  buffer.

### Fixed

- **A buffer left forced forever.** Studio mode now notes the quantum it
  forced in PipeWire's settings (`nirux.studio.quantum`). A forced quantum
  equal to that note when studio mode turns on is a leftover of an earlier
  session that never turned off (it was taken for someone's choice and
  kept after every studio session, as on othala at 128); it now ends with
  studio mode. A quantum someone else forced is still left alone.
- The xrun advice names the DAW's PLAY buffer, `niructl studio buffer` and
  `pipewire_quantum_play` for playing and mixing, and says to record at
  the smaller size.

## 0.58.1

### Fixed

- **Studio mode forces the buffer again after PipeWire restarts.** PipeWire
  forgets `clock.force-quantum` and `clock.force-rate` when it starts again
  (its user service restarted, a crash, an update), so a DAW at 128 frames
  fell back to 1024 or to what the device asked for, and the xrun watch
  followed the old process. While studio mode is on, the session daemon
  looks every 3 seconds for PipeWire's process; when it changes, it sets
  the saved quantum and rate again (only where the value is unset: one
  someone else set is left alone) and starts the xrun watch again. The
  session log says "PipeWire started again".

## 0.58.0

### Changed

- **NIRUDAW turns studio mode on like REAPER.** `nirudaw` (NIRUDAW's
  window class) is in the default `[studio] daw_classes`, so opening it
  selects the performance power profile on the charger (on an Intel
  laptop or desktop on the balanced profile the DSP worker threads ran at
  0.9 GHz instead of 3.8 GHz), pauses the idle lock and the compositor and
  sets `pipewire_quantum` (256 unless set: set it to 128 to record at
  128 frames, or 0 to leave NIRUDAW's own buffer). A `daw_classes` list of
  your own is kept as it is: add "nirudaw" to it.

### Fixed

- **Studio mode's xrun warning no longer counts the quantum switch.** Turning
  studio mode on forces PipeWire's quantum, and a DAW opening its device with
  another buffer changes it again; both drop a few blocks by themselves (12
  xruns when NIRUDAW started, then none). Xruns within the new `[studio]
  xrun_grace_seconds` (default 10, 0 to 120) of the watch starting, or of a
  driver appearing or changing its quantum or rate, are left out; `niructl
  session status` says how many.

## 0.57.0

### Changed

- Bundles NIRUBAR 0.49.0: the new `awake` module (who keeps the screen
  awake, with a row to ignore one program's request) and `xruns` module
  (studio mode's audio dropout warning), both hidden until needed.

### Added

- **Who keeps the screen awake, and ignoring one request.** NIRUIDLE
  publishes the holders of the idle ladder on the root window as
  `_NIRUIDLE_HOLDERS` (keep awake with its expiry, the session holder such
  as studio mode, and each program request with its cookie), which
  NIRUBAR's new `awake` module (now in the default `[bar] modules`, after
  `dnd`) shows as an eye with a panel. `niructl idle ignore COOKIE|APP`, or
  the panel's row, makes NIRUIDLE stop counting that one request (Helium's
  video wake lock, say) until the program ends it; the program's next
  request counts again. `niructl idle status` names each request's cookie
  and the ignored ones. New D-Bus method `IgnoreInhibit(u) -> b` on
  `org.nirux.Idle` at the ScreenSaver paths.

- **`niructl display doctor --fix` upgrades profiles saved before screen
  identities.** A profile saved before 0.17 names connectors only and took
  whatever monitor was on them: othala's login profile for two HP screens
  (the upper one inverted) was applied to a Dell P3425WE on the same
  DisplayPort. For each such entry the doctor now checks the monitor on its
  connector: it fits when it has the saved mode as its own size and offers
  the saved rate. `--fix` saves the monitors' identities with a profile whose
  entries all fit, and flags one with an entry for another monitor
  (`stale = "why"` in `displays.toml`): it is kept, but never applied
  automatically or at login, and reported until it is deleted or saved
  again. It backs up `displays.toml` to
  `~/.local/state/niruwm/display-backups/` first and never changes the
  screens. Plain `display doctor` says what `--fix` would do (`fix:` lines;
  `fix`, `fixed`, `backup`, `stale` and `migration` in `--json`).

- **Studio mode on a laptop asks for the charger and takes performance
  when it comes.** On battery studio mode still leaves the power profile
  alone (`power_profile_battery = "keep"`), now with one notification,
  before DND turns on, asking to plug in the charger (`[studio]
  battery_notice`, default `true`). Plugged in while studio mode is on, the
  session daemon selects `power_profile` (`performance`) and says so; `studio
  off` puts the profile from before back. Machines without
  power-profiles-daemon are left alone, as before.
- **Studio mode watches for xruns.** While it is on, the session daemon's
  new `studio` part reads one `pw-top -b` and counts each audio driver's new
  xruns. More than `[studio] xrun_limit` (3) within `xrun_window_seconds`
  (30) put one warning on the root window (`_NIRUWM_XRUNS`) that NIRUBAR's
  new `xruns` module shows as a warning sign (now in the default `[bar]
  modules`, after `awake`): the count, the buffer in use and advice (twice
  the frames through `pipewire_quantum` or the DAW, a busy CPU or a USB hub
  at 2048 frames or more, and the power profile when it is not
  performance). It is not a notification, so studio mode's DND does not
  hide it. Later bursts update the same warning; it stays until dismissed
  (`niructl studio xruns dismiss` or the panel's Dismiss) or until studio
  mode ends. `niructl studio xruns` prints it. `xrun_watch = false` turns
  the watch off. pw-top runs only while studio mode is on.

- **Monitor KVM keys.** A monitor with a built-in KVM switch (the Dell
  P3425WE: USB-C to one computer, DisplayPort and USB-B to another) changes
  input with `Super+Ctrl+Alt+1`, `Super+Ctrl+Alt+2`, ... over DDC/CI (VCP
  0x60, ddcutil from `nirux extras install ddc`). `niructl kvm setup` learns
  each computer's input from the monitor itself and writes
  `~/.config/niruwm/kvm.toml` (monitor by EDID identity, input key, value,
  host; `modifiers`, `ddcutil_args`; kvm.example.toml). The keys are bound
  only when the file names a monitor, do nothing while it is not connected
  and are hidden from the cheat sheet then. `niructl kvm list [--json]`,
  `niructl kvm switch N|HOST [--quiet]`.

### Fixed

- **A profile saved before 0.17 is no longer applied to another monitor on
  its connector.** Automatic switching skips it and `niructl display startup
  apply` at login refuses it (with the reason in the session log) when the
  monitor on a connector plainly is not the one it was saved for, also
  before `doctor --fix` has run.

### Tests

- `tests/idle-app-inhibit.sh`: `niructl idle ignore` on a held request (the
  screensaver then comes, status lists it as ignored, an unknown cookie is
  refused) and the program's next request counting again.
- `tests/studio-power.sh` (private Xvfb, fixture power supply, stand-ins for
  powerprofilesctl, pw-top and notify-send): the charger notice on battery,
  performance once plugged in, the old profile back at `off`, the xrun
  warning on the root for 4 xruns in 30 s with advice and no notification,
  its count updated by a later burst, dismiss and a new burst, and the
  warning and pw-top gone when studio mode ends. Unit tests for the pw-top parser, the
  counter and the advice.
- `tests/display-migrate.sh`: `display doctor` and `--fix` with a fake
  `xrandr` (EDIDs for two HP screens and a Dell P3425WE): report, backup,
  flag, login refusal, upgrade, no screen changes. Unit tests for the entry
  check and the profile verdicts.

## 0.56.0

### Changed

- Bundles NIRUBAR 0.48.1: a bar whose monitor was replaced in one step by a
  wider one (a laptop panel switched off for an external screen) is drawn
  across its new width again, and the monitor that left gets a bar again
  when it comes back.

### Added

- **Autostart and recipes wait after each app by its kind.** The next app
  used to start as soon as the previous app's window appeared. Now it waits
  `[autostart] wait_terminal_ms` (default 1000) after a terminal (niruterm,
  kitty and other terminals), `wait_browser_ms` (2000) after a browser or
  web app (Helium, Chromium family, Firefox, `niruwebapp`, webapp
  wrappers), `wait_chat_ms` (3000) after Discord and its clients and
  `wait_other_ms` (0) after anything else. `wait_after_ms` on one
  `[[autostart.apps]]` or `[[recipes.apps]]` entry sets its own wait. The
  kind comes from the command (through `env` and `flatpak run`) or the
  `class`. An app without a `class` keeps its 250 ms spacing unless its
  kind waits longer; the last app of a workspace group waits the longer of
  its wait and `settle_seconds`. A workspace switch by the user still
  stops the sequence at once, now also during `settle_seconds`. New test:
  `tests/autostart-waits.sh` (private Xvfb).

### Fixed

- **A locked screen always goes dark.** A program's request to keep the
  screen awake (org.freedesktop.ScreenSaver Inhibit, such as a browser tab's
  video wake lock held since login) paused the whole idle ladder, also behind
  the lock, so a screen locked by hand stayed lit for good. Now a program's
  request holds the screensaver and the idle lock only while the screen is
  unlocked; once locked (the idle lock, Super+Escape, `niructl lock` or
  another locker's window) the display goes off `dpms_off_after_lock`
  minutes after the lock as usual, and a program's `SimulateUserActivity`
  no longer counts as activity behind the lock. A request still does not
  light a dark locked display. `niructl idle on`, studio mode, presenting
  and desktop modes that keep the screen awake hold everything as before,
  locked too. New test: `tests/idle-app-lock.sh` (private Xvfb and session
  bus).
- **A screen that comes back is lit again, with automatic switching on or
  off.** A monitor plugged in later, or back from a deep sleep (often on
  another connector), stayed `connected` without a mode until `xrandr` was
  run by hand; with the lid closed the user saw "no signal". The display
  watcher now lights a screen that came (back) without a picture, and any
  connected screen when nothing that counts is lit (with the lid closed,
  only the panel lit while an external screen is connected counts as
  nothing). It chooses the layout as automatic switching does: a profile
  that fits by identity, else the last layout for these screens, else side
  by side at preferred modes, upright. A screen still dark is tried again
  after 2, 4, 8, 16 and 32 s. A screen turned off by hand while another one
  shows the desktop stays off. The same rule runs when the watcher starts.
- **A screen that returns on another connector is a change.** The watcher
  compared only the identities of the screens, so a monitor that left `DP-1`
  and came back on `DP-3` within one settle window was not noticed; it now
  also compares the connectors.
- **A screen without an EDID is never rotated from the memory.** Such a
  screen is remembered by connector name only and may be another monitor;
  it keeps the remembered mode and position but is upright. Profiles saved
  with identities were already never applied to other monitors on the same
  connector; unit tests now hold that.

### Tests

- `tests/display-dark.sh`: the watcher on a private Xorg with the dummy
  driver lights a dark screen with automatic switching off and on, and
  keeps a manual change. Unit tests for the dark and arrival rules, profiles
  for other monitors and unknown screens.

## 0.55.2

### Changed

- Bundles NIRUBAR 0.48.0: the `vault` module, NIRUVAULT's sync status with
  a menu (the projects that need a look, Sync now, Pause, NIRUVAULT). It is
  in the default module list after `nirusec` and draws nothing without
  NIRUVAULT.

## 0.55.1

### Changed

- Bundles NIRUBAR 0.47.1: the disk warning no longer measures network
  filesystems (NFS, SMB, SSHFS), such as the NIRUX media share.

## 0.55.0

### Added

- **Super+Ctrl+R: RETROMODE.** Opens NIRUTERM's full-screen retro terminal
  (`niruterm retromode --toggle`, NIRUTERM 0.6.0) with the profile used
  last (C64 at first), and closes it again. The key was free in NIRUWM,
  NIRUX and the REAPER keys. It is listed in the cheat sheet under Apps and
  launchers.

## 0.54.0

### Fixed

- A screen that did not wake from DPMS off is brought back. On a laptop
  with an ultrawide screen behind a dock (DisplayPort MST, `DP-1-1`) the
  screen stayed black after `dpms force on` although X said "Monitor is
  On", until its power was switched off and on. NIRUWM now hears every DPMS
  change (DPMS 1.2 `InfoNotify`, so also the wake X does by itself on
  input) and every resume from sleep, and 3 seconds later looks at each
  screen X drives: RandR `link-status` and the kernel connector in
  `/sys/class/drm` that RandR's `CONNECTOR_ID` names (status, enabled,
  dpms, EDID). One line per screen goes to the session log. A screen that
  did not wake (link Bad, or the kernel connector disconnected, without an
  encoder, not DPMS On or without EDID) is re-set once: its CRTC off and on
  with the same mode, position, rotation and outputs, under a server grab.
  A second look only reports; a screen that woke is never touched.

### Added

- `[idle] display_wake_check` (default `true`): `false` or `"off"` turns
  the check off, `"mst"` also re-sets every DisplayPort MST screen once
  after each wake, for a dock whose screen stays black although the check
  finds nothing wrong. See "Screens after a DPMS wake" in
  docs/REFERENCE.md. The key is in `[idle]`, whose keys NIRUBAR does not
  check, so the bar accepts it without a new release.

## 0.53.0 (2026-12-19)

### Changed

- On battery the power profile stays `balanced` while the charge is at or
  above `[battery] power_saver_below_percent` (new, default 30) and turns
  to `power-saver` only below it; it goes back to `balanced` at the
  threshold plus 5 or on AC. On an AMD Strix Point laptop power-saver
  capped the processor at 2 GHz (platform profile low-power, EPP power),
  and the screensaver, NIRUNOTE and the rest lagged on battery at 80 %.
  0 never uses power-saver on battery, 100 keeps it for the whole battery
  (the behaviour before 0.53). The session daemon looks at the charge on
  battery uevents and once a minute; a profile set by hand holds, studio
  mode holds it until it ends, and the change is said once ("Power profile
  power-saver: battery below 30 %"). AC and frugal mode are unchanged.
- `niructl powerprofile status` also shows `battery_percent` and
  `power_saver_below_percent`, and `auto_target` follows the charge.

### Fixed

- A desktop mode baseline no longer keeps a power profile the battery
  automation chose. `niructl mode baseline save` (and the first capture) on
  battery stored `power_profile = "power-saver"`, and every mode change put
  it back, also on AC with a profile set by hand. The baseline now stores
  `power_profile = "auto"` when the battery settings decide. Putting a
  baseline back, the battery settings decide while `auto_profile` is on, a
  profile set by hand holds, and an old `power-saver` that equals
  `profile_on_battery` is not pinned on AC, so existing baselines need no
  edit.
- The `embed/` library packages (`niruwm-embed-idle`, `-clipboard`,
  `-gestures`) name `nirufont-icons` again, which the shared config and
  layout code use since 0.46, so NIRU-SESSIOND builds from this version
  and runs the new battery policy in its session task.

## 0.52.0 (2026-12-18)

### Added

- The desktop reloads by itself after a NIRUX update. `nirux update` run
  without the session's display (over SSH, a rollout, the nightly update)
  leaves `~/.local/share/nirux/reload-pending`; NIRUWM then restarts in
  place at a safe moment, every window, workspace and layout kept, and
  NIRUNOTIFY says "NIRUX updated to X: desktop reloaded". Set in
  `~/.config/nirux/update.toml`: `[update] auto_reload = "unlock"` (the
  default: 3 s after the next unlock), `"idle"` (also after
  `auto_reload_idle_minutes`, default 10, without input while unlocked) or
  `"off"`. Never while locked, with a fullscreen window shown, in a desktop
  mode other than default or evening, with studio mode or a presentation
  holding the screen awake, or while REAPER runs or NIRUCLIP or OBS
  records; it then waits for the next unlock. It runs once: the marker is
  taken before the restart, and one older than the running manager is
  removed. A failed restart leaves a notification with the fix.
- `niructl auto-reload status` shows the setting, what waits and why;
  `niructl auto-reload --trigger unlock|idle` is what NIRUWM starts.
- `niructl tip --auto`, which an older NIRUWM runs after each unlock,
  applies a waiting reload under a manager older than 0.52, so the first
  update to this version is loaded the same way.
- tests/auto-reload.sh: the whole path in a private Xvfb (unlock, never
  twice, stale marker, meeting mode, fullscreen, REAPER, idle, off, and an
  older NIRUWM with the new niructl).

## 0.51.2 (2026-12-16)

### Changed

- Bundles NIRUBAR 0.47.0 (the calmer power hog icon: averages over a
  window, hysteresis, icon only, and day totals for the weekly report).
- `config.example.toml` describes the new `[bar.powerhog]` keys and
  defaults (`cpu_percent = 80`, `wakeups = 2000`, `window_seconds = 120`,
  `clear_percent = 50`, `min_shown_seconds = 60`).

## 0.51.1 (2026-12-16)

### Added

- A small event record for the NIRUX weekly report (`nirux report week`):
  `~/.local/state/nirux/events.log` gets one line when the session starts
  (with the boot time, for the time from boot to the desktop), restarts in
  place, starts again after a crash or ends, when the bar crashes and is
  started again, when the desktop mode changes (its name only) and when the
  machine wakes from sleep (how long it slept). Only numbers and mode names,
  never window titles; written on these events only, kept under 128 KiB.

## 0.51.0 (2026-12-15)

### Added

- Automatic meeting mode, `[modes.auto_meeting]`, on by default. While a
  call app (a browser with Teams, Meet or Jitsi, Zoom, Discord, Slack ...)
  uses the microphone or a camera for `start_seconds` (8), meeting mode
  comes on with only the keys meeting defines; it never unmutes the
  microphone. `end_seconds` (45) after the call, the mode before it and the
  Do Not Disturb level from before the call come back, unless DND was
  changed during the call. A mode chosen during the call stays; meeting,
  strict, studio, present and game are left alone. DAWs, Wine and JACK
  clients never count (`ignore` wins over `apps`). NIRUWM reads NIRUBAR's
  PipeWire snapshot (`_NIRUBAR_AUDIO`), so nothing polls. Source
  `auto:call`, `niructl mode apply --after-call`, tests/auto-meeting.sh
  (CI).
- NIRUX tips: `niructl tip [next|--list|on|off|status]`. NIRUWM starts
  `niructl tip --auto` 90 s after a fresh login and 20 s after an unlock.
  At most one low notification a day (or a week, or only after updates),
  never while locked, in Do Not Disturb, or in a mode other than default or
  evening. Tips come from the manual's `tips.toml` plus one per default key,
  always with your own keys; tips about features already in use are
  skipped, new ones come first after an update. Settings in
  `~/.config/nirux/tips.toml`, state in `~/.local/state/nirux/tips`.
  tests/tips.sh (CI).
- Accepts `[bar.powerhog]` (NIRUBAR 0.46) and adds `powerhog` to the
  default bar modules after `dnd`. Bundles NIRUBAR 0.46.0.

## 0.50.0 (2026-12-15)

Bundles NIRUBAR 0.45.0: which workspaces the bar shows and their style.

- Super+Alt+W cycles which workspaces the bar shows: all, occupied (with
  windows and the active one), active, none. Super+Alt+Shift+W cycles the
  style: numbers, retro (chrome block digits with a 150 ms transition),
  icons, words, roman. Both keys were free in NIRUWM, NIRUX and the REAPER
  studio keys. The cheat sheet lists them.
- `niructl bar workspaces [status | show all|occupied|active|none|next|prev |
  style numbers|retro|icons|words|roman|next|prev]` checks the words and
  hands them to NIRUBAR (no display needed); a wrong word is an error.
  tests/niructl-args.sh covers it.
- `[bar.workspaces]` (show, style, animate, icons, words) is accepted in the
  shared file and described in config.example.toml.

## 0.49.2 (2026-12-14)

Bundles NIRUBAR 0.44.3: the default `dnd` bell renders only when Do Not
Disturb changes (a watch on NIRUNOTIFY's state folder) instead of every
second, so the idle session keeps its wake-up rate.

## 0.49.1 (2026-12-14)

Bundles NIRUBAR 0.44.2: the `dnd` bell is in the default bar modules again,
right after `mode` (also in config.example.toml).

### Fixed

- `niructl dnd` without a word panicked (index out of range); it now prints
  the Do Not Disturb status, like `niructl dnd status`. Every niructl
  subcommand that passes the rest of its arguments on now takes them
  checked, so a missing argument gives an answer or an error, never a
  panic. New test: `tests/niructl-args.sh`.

## 0.49.0 (2026-12-14)

Bundles NIRUBAR 0.44.1 (it accepts the new `[reopen]` table in the shared config.toml).

### Added

- **Super+Shift+T reopens the last closed window.** NIRUWM remembers the
  last 10 closed windows in memory: the program's command line
  (`/proc/PID/cmdline` through `_NET_WM_PID`), its working directory, and
  the screen and workspace. The key starts the newest one again in that
  directory and puts its window on that workspace, shown and focused (a
  one-shot placement matched by process, else by window class, for 10
  seconds). Each press goes one further back; a reopened entry leaves the
  list, so it is never started twice. Not remembered: windows without a
  pid, programs started through a shell or interpreter wrapper, dialogs,
  scratchpads and NIRUX's overlays (lock, screensaver, demo, launcher, bar,
  notifications). The list survives `niructl restart-wm` and a crash
  restart (root property `_NIRUWM_CLOSED`), not a new login.
- `niructl reopen-closed` (action `reopen_closed`, also for `niructl do` and
  `[[keys]]`) and `niructl closed [--json]`, which lists the remembered
  windows, newest first.
- `[reopen] enabled` (default `true`) turns it off. The key is a new
  default, so existing configurations get it without a change.
- An Xvfb test (tests/x11.rs) closes a terminal on workspace 3 with
  Super+Q, reopens it from workspace 1 with Super+Shift+T and checks the
  workspace, focus, working directory and that a second press starts
  nothing.

## 0.48.0 (2026-12-14)

Bundles NIRUBAR 0.44.0.

### Changed

- **A shorter idle chain, and a shorter one on battery.** The defaults are
  now: screensaver after 15 minutes, lock 5 minutes later, display off 5
  minutes after the lock (was 15/15/15). On battery the lock and the
  display-off come after 2 minutes each. New `[idle]` keys
  `screensaver_timeout_battery`, `lock_after_screensaver_battery` and
  `dpms_off_after_lock_battery` (defaults 15, 2, 2); a computer without a
  battery always uses the AC values, and a battery key that is not set is
  the shorter of its default and the AC value, so a shorter or zero AC
  choice is never made longer on battery. NIRUX 0.15.28 moves values that
  are still the old default 15 to 5 once (with a config history entry).
- **Plugging in or out takes effect at once**, also while the screensaver or
  the lock shows: NIRUIDLE looks at the power source on every step (and on
  power_supply uevents when udev filters them), so a step whose new time
  has passed comes at once; nothing already shown is taken back.
- **Display-off is timed from the lock**, or from the last input at the lock
  screen, whichever is later. A lock by hand (Super+L, `niructl lock`) now
  gets the same 5 (battery 2) minutes; before, display-off waited for the
  whole idle chain counted from the last input. Input at a dark lock screen
  lights it and the wait starts again.

### Added

- NIRUIDLE tells the screensaver and the idle lock when the last real input
  was (`NIRU_LAST_INPUT`, Unix seconds) for their AFK time.
- `niructl timing show` prints the battery values and the current power
  source; `niructl timing set` takes the `_battery` keys.
- `niruidle --config` prints both sets and the current source.
- tests/idle-battery.sh (private Xvfb, fake power supply, a six-second
  minute through `NIRUIDLE_TEST_MINUTE`): AC chain, unplugging mid-chain,
  a lock by hand, unplugging while locked, a session inhibition (studio
  mode, presenting) holding the ladder and lighting a dark lock.

### Unchanged

- Programs' requests (`honor_app_inhibit`: video, calls, presenting), studio
  mode, `niructl idle on|off` and desktop modes that keep the screen awake
  hold the whole ladder as before.

## 0.47.0 (2026-12-13)

Bundles NIRUBAR 0.44.0.

### Added

- Desktop modes start from this computer's baseline and never stack. The
  baseline, `~/.config/niruwm/mode-baseline.toml`, holds brightness per
  screen, night light, volume, microphone level and mute, power profile and
  Do Not Disturb (only what the computer has); it is taken the first time a
  mode is chosen. `niructl mode baseline show [--json] | save | reset`.
  Going to default puts the baseline back; meeting then evening is the same
  as default then evening.
- New modes: `strict` (strict focus: every notification held through
  `nirunotify --dnd hold`, `bar: strict` so the bar shows only the clock) and
  `evening` (night light 2700 K, screens at 40 %, volume 10 points down).
  Meeting now sets `dnd meeting`, unmutes the microphone, picks the balanced
  profile and keeps the screen awake; focus dims 15 points and asks for a
  quiet bar; studio adds Do Not Disturb and performance.
- `normal` is now called `default` (`normal` and `clear` still work, as do
  `mode clear`, `mode stop`, `mode focus` and `mode presentation`).
- Modes of your own with `[[modes.custom]]` and changes to the built-in ones
  with `[modes.NAME]` (keys: dnd, power_profile, brightness,
  brightness_delta, night_light, volume, volume_delta, mic, mic_level, bar,
  studio, idle_inhibit, minutes, label, icon, description).
- `mode list --json` adds `bar`, `nirufont` (icon name), `custom` and
  `minutes`; `mode status --json` and the subscribe `mode` event add `bar`
  and `label`.
- The chosen mode survives a reboot (`~/.local/state/niruwm/desktop-mode`);
  a timed mode whose time ran out meanwhile is dropped.
- Super+Ctrl+Escape (`desktop_mode default`) ends strict focus or any mode;
  it is in the key sheet. (Super+Shift+Escape stays suspend.)
- `niructl dnd meeting|hold` and `--minutes N` / `--until HH:MM` go through
  to NIRUNOTIFY; an older NIRUNOTIFY gets plain `on`.
- `niructl brightness list [--json]`, `set N --display NAME|all` and
  `up|down --display NAME`: external screens over DDC/CI when ddcutil is
  installed and the I2C devices are open to you. The screens are found once
  (`ddcutil detect`) and cached in `$XDG_RUNTIME_DIR/niruwm/ddc-displays`
  until other screens are connected; never probed on a timer. The built-in
  panel's path is unchanged.

- The shared config accepts NIRUBAR's new `[bar]` keys `quiet_hide`,
  `[bar.contextual]` and `[bar.history]` (read by the bar, ignored here).

### Changed

- Logging out no longer forgets the desktop mode; it puts back the
  baseline's Do Not Disturb and power profile, and the mode comes back at
  the next login.
- `niructl studio on|off` and `present on|off` typed by hand still become
  the desktop mode, but keep their own exact undo: no baseline is applied
  when they come or go.

## 0.46.0 (2026-12-12)

Nirufont is the suite's look (bundles NIRUBAR 0.43.0, which draws its text in
Nirufont Mono and every module, layout and mode icon from Nirufont's icon
set, with the old fonts as fallback).

### Added

- `niructl layouts --json` and `niructl mode list --json` give each layout
  and mode its Nirufont icon: `nirufont_icon` (the character; the Solid
  drawing is at + 0x8000, for an active mode) and `icon_name` (`layout-tile`,
  `layout-monocle`, `layout-scroll`, `mode-focus`, `mode-meeting`,
  `mode-present`, `mode-studio`, `mode-game` ...). `icon` is unchanged (the
  Nerd Font / Font Awesome 4 glyph), so a program that has not learnt the new
  keys, or a computer without Nirufont, draws as before.

### Changed

- The config example and reference describe the Nirufont defaults: the bar's
  font is Nirufont Mono (JetBrains Mono and DejaVu Sans Mono without it), a
  `font_path` still wins, and the icon workspace preset draws Nirufont icons.
  No key changed; `icons`, `tags`, `workspace_layout` and `font_path` mean
  what they meant.

## 0.45.0 (2026-12-10)

Brightness that follows the eye, and a dimmer bottom end (bundles NIRUBAR
0.42.0, which shows the same percent).

- `niructl brightness up|down|set N|status` use the exponential curve of
  `brightnessctl -e` (exponent 4): raw = floor + (p/100)^4 x (max - floor).
  Every step looks about as big as the next; before, the linear steps did
  little in the upper half and jumped at the bottom. The lowest raw value
  written is 1, never 0, so no panel switches off. A step that would round to
  the same raw value moves by one raw unit, so a key press always changes
  something until the end of the scale.
- `[brightness] dim_below_floor` (default true): many laptop panels (amdgpu
  on HP models) still give about 5 % of the real backlight at the lowest raw
  value. With it on, 0 to 9 % keep the backlight at its floor and dim the
  picture in software through the X gamma: 5 % is a factor of 0.725, 0 % is
  0.45 (dim but clearly visible, never black), 10 % is the backlight floor at
  full picture. Night light and the dim go through one gammastep call
  (colour temperature and dim together, under a lock), so neither undoes the
  other and nothing flashes in between. Needs gammastep and the X display;
  without them the scale stops at the floor. A dim belongs to one X server:
  after a new login it no longer counts.
- `niructl brightness info`: device, raw value, percent, dim setting, the
  software dim in force and the top of each gamma ramp.
- niructl reads the backlight from sysfs itself and writes it there when the
  user may (the NIRUX udev rule), else through brightnessctl.
  `NIRUCTL_BACKLIGHT_DIR` points it at a fake backlight for tests.
- niructl sends no OSD or sound while `NIRUCTL_NO_NOTICES` is set (tests).
- tests/brightness.sh: curve, dim steps, night light combined both ways,
  reset at 10 %, a dim from another X server, dim_below_floor = false; runs
  in CI in a private Xvfb (the gammastep calls are logged and checked, since
  Xvfb reports its gamma ramps unreliably).

## 0.44.1 (2026-12-10)

Bundles NIRUBAR 0.41.4: a workspace NIRUWM saves with one of the 0.43
layouts (bstack, bstack-horizontal, deck, grid, gaplessgrid) no longer makes
the shared configuration file invalid for the bar.

## 0.44.0 (2026-12-10)

- `[battery] frugal_compositor` (default true): false keeps the compositor
  (transparency, shadows) on battery while frugal mode still stops the
  bar's title scroll. A change on battery applies at once. NIRU Settings
  shows it under Window manager, Battery and power.
- The session daemon (also inside NIRU-SESSIOND) waits for the compositor it
  starts again on AC (one thread asleep in waitpid, no wakeups) and reaps a
  compositor it stops: no more `[picom] <defunct>` after frugal or studio
  mode stopped it (found on niruxwork). tests/frugal.sh checks for zombies.
- The frugal mode log line, notice and `niructl frugal` say what it really
  does: the screensaver and lock screen keep their look unless their own
  `battery_saver` is on (it said "screensaver/lock animation off").

## 0.43.3 (2026-12-09)

Bundles NIRUBAR 0.41.3: in the layout list and the mode panel the icons get
a measured column, so a wide Font Awesome glyph never overlaps its label.

## 0.43.2 (2026-12-09)

- Mode icons are Font Awesome 4 glyphs (clock, crosshairs, users, desktop,
  headphones, gamepad): they draw on every NIRUX host, also one with only
  Font Awesome 4 and no Nerd Font. A test keeps them in that range.
- `[bar] layout_icon` (`classic` or `per-layout`, read by NIRUBAR 0.41.2) is
  accepted, so a config that sets it still starts the session.
- Bundles NIRUBAR 0.41.2: the layout module shows one stable icon and the
  layout's name again; per-layout glyphs are opt-in.

## 0.43.1 (2026-12-09)

Bundles NIRUBAR 0.41.1.

### Added

- **Remote module in the default bar**: `remote` (NIRUREMOTE sessions,
  NIRUBAR 0.41.0) sits right before `tailscale` in the default module list.

### Fixed

- **Deck icon drawn as a box**: the deck layout's glyph (U+F1B7C) is newer
  than the Nerd Fonts on Void and Debian hosts; it is now the cards glyph
  (U+F0638). A test checks every layout and mode icon against the glyphs
  of the oldest Nerd Fonts NIRUX installs.

### Changed

- **NIRUREMOTE private desktops**: `niruwm-session` run by
  `niruremote-desktop` (`NIRUREMOTE_DESKTOP` set) is not counted as a login
  for the NIRUX rollback, starts no Polkit agent (a second agent failed with
  "an authentication agent already exists") and no touchpad gestures, skips
  the startup display profile, the battery limit and `niruio heal`, and runs
  the session daemon with only the lock before suspend. The physical session
  keeps the power profile, places and display profiles.

## 0.43.0 (2026-12-09)

Needs a NIRUBAR that accepts the new layout names in `[monitors] layouts`,
the `[scroll]` table and `[bar] mode_visibility` (NIRUX phase 9); an older
bar rejects a config that uses them.

### Added

- **Five new layouts**: bstack (Super+Ctrl+B), bstack-horizontal
  (Super+Ctrl+Shift+B), deck (Super+Ctrl+D), grid (Super+Ctrl+G) and
  gaplessgrid (Super+Ctrl+Shift+G). Thirteen layouts in all, saved per
  workspace and restored by restart-wm.
- **cfacts**: a size weight per window in the stack of tile, left, bstack,
  bstack-horizontal and deck. Super+Shift+L grows it, Super+Shift+H shrinks
  it (0.25 to 4), Super+Shift+O resets it. Kept through restart-wm.
- **Scroll columns** (niri style): each column is 1/3, 1/2, 2/3 or full
  (Super+Ctrl+W next, Super+Ctrl+Shift+W previous, `niructl layout scroll
  width W`), holds one or more windows (Super+Ctrl+I consume, Super+Ctrl+X
  expel), and the view glides to the focused column (`[scroll]
  animation_ms`, default 160; `center = "always"` keeps it in the middle;
  Super+Ctrl+Shift+C centres once). Super+Alt+Left/Right move between
  columns, Super+Alt+Up/Down within one; the Shift forms move the window or
  column. Columns and widths survive restart-wm. The look by default is
  unchanged: two half-width columns.
- **Event stream**: `niructl subscribe [--events LIST]` prints a `hello`
  line with the whole state, then `workspace`, `layout`, `window`, `tabs`,
  `mark` and `mode` events as line-delimited JSON. It exits 0 when the
  window manager goes (restart-wm included), so clients start it again. No
  polling: NIRUWM writes its state to the root property `_NIRUWM_STATE`
  when it changes, and the stream reads it on PropertyNotify.
- **Desktop modes**: normal, focus, meeting, present, studio and game in one
  engine (`niructl mode list [--json]`, `mode set NAME [--minutes N]`,
  `mode clear`). Automatic studio (a DAW window) comes first, then the
  chosen mode, then automatic presenting. DND, keep-awake and the power
  profile are changed only when nobody else holds them and put back when
  the mode ends, a timer runs out or the session ends. Meeting mode runs
  NIRUIO's doctor for the microphone and camera when NIRUIO is installed.
  The choice survives restart-wm.
- `niructl layouts --json`, `layout set|next|prev`, `layout ratio set R`,
  `layout master set N`, `layout cfact F`, `window focus|close ID`,
  `mark jump X`; `niructl do` gained `cfact`, `scroll_width`,
  `scroll_consume`, `scroll_expel`, `scroll_center`, `master_ratio`,
  `nmaster`, `focus_window`, `close_window` and `desktop_mode`.
- Super+Alt+Shift+K removes the focused window's mark. `niructl debug
  windows` shows each window's mark.
- The Super+E overview state (`state.json`) describes a Scroll workspace as
  a strip of all its columns, with `visible: false` for the ones off the
  screen (they are unmapped, so the overview draws a labelled placeholder).
- `[bar] mode_visibility = "always" | "active"` for NIRUBAR's mode icon, and
  "tabs" after "workspaces" in the default bar modules.
- **NIRU-SESSIOND**: when `niru-sessiond` is installed (and `START_SESSIOND`
  is not 0), the session runs the session daemon, the idle ladder, the
  clipboard history and the gesture bridge as its tasks in one process.
  `START_IDLE`, `START_GESTURES` and `START_SLEEP_LOCK` still apply. It falls
  back to the separate programs when it is missing or does not start. A
  crash during the session (abort, SIGSEGV) starts it again after 1 s, then
  2 s; after a third death within 10 minutes the separate programs take
  over for the rest of the session (logged). restart-wm replaces it only
  when its program changed and the screen is not locked.
- `embed/`: the helpers as library packages for NIRU-SESSIOND (not built
  here).

### Changed

- `niructl mode focus|presentation [MIN]` and `mode stop` are now forms of
  `mode set focus|present --minutes MIN` and `mode clear`; `niructl studio`
  and `niructl present` still work and are seen as the studio and present
  modes. The session end runs `niructl mode clear --session-end`.
- `niructl subscribe`: the first line is `hello`; window events carry `id`
  as hex text (the numeric `window` stays); the binding mode event is now
  `binding_mode` (the `mode` event is the desktop mode).
- Tabs: in monocle and deck the focus keys (Super+J/K) go to the next and
  previous tab.
- GTK_THEME is no longer exported when NIRUX manages the GTK theme
  (`NIRUX_THEME_APPS_GTK=1` in `~/.config/nirux/theme/apps.env`), and
  `QT_QPA_PLATFORMTHEME=qt5ct` is set when qt5ct or qt6ct is installed (a
  value set before the session is kept).

## 0.42.2 (2026-12-08)

Bundles NIRUBAR 0.39.2 (the bar sets `WM_CLASS` nirubar/Nirubar).

### Changed

- On Void the session waited up to about 1.5 s for PipeWire's default output
  before it started the window manager. It now polls for at most 0.4 s
  (`NIRUWM_SINK_WAIT` polls of 50 ms, default 8) and goes on; the bar's
  volume module and the startup sound follow the output when it comes, and
  a background check logs it if it is still missing after 5 s.

## 0.42.1 (2026-12-08)

Bundles NIRUBAR 0.39.1: after presenting (or on battery with a long media
title) the bar no longer keeps "+N" modules in overflow beside empty space.
No changes in NIRUWM itself.

## 0.42.0 (2026-12-08)

Bundles NIRUBAR 0.39.0 (it accepts the new `[notices]` table; older bars
reject it).

### Added

- **The session says what it changed by itself.** Frugal mode on and off,
  the automatic power profile and the night light's evening and morning
  (fixed and gradual modes) each send one notification (app `NIRUX`,
  category `x-nirux.auto`) with where to change it, and the `x-nirux-open`
  hint that NIRUNOTIFY turns into a **Settings…** action
  (`nirusettings --show niruwm:battery.frugal`, `niruwm:battery.auto_profile`,
  `niruwm:nightlight.mode`). The changes of one plug are one notification.
- `[notices] auto_changes` (default true) switches them off;
  `NIRUCTL_NO_NOTICES=1` too. NIRUBAR accepts the new table in the shared
  file.
- `niructl notifications` opens or closes NIRUNOTIFY's notification centre.

### Changed

- The session starts the Polkit authentication agent with `NO_AT_BRIDGE=1`,
  so login no longer starts the accessibility bus (`at-spi-bus-launcher`, a
  third `dbus-daemon` and `at-spi2-registryd`) for a window that is rarely
  shown. An application that needs the bus still starts it.

## 0.41.1 (2026-12-08)

Internal cleanup and test hygiene, no change in behaviour. Needs nirux-ipc
0.3.0. Bundles NIRUBAR 0.38.1 (the same cleanup).

- The kernel uevent socket of `niructl session` (udev's broadcast with a
  BPF subsystem filter) now comes from `nirux_ipc::uevent` instead of a
  copied file.
- `_NIRUWM_MODE`, `_NIRUWM_MARK` and `_NIRUX_FRUGAL` are taken from the
  nirux-ipc registry; the names and formats are unchanged.
- Docs: `config.example.toml` and `docs/REFERENCE.md` say that frugal mode
  leaves the screensaver and the lock screen at their full look unless
  their own `battery_saver = true` is set (NIRUSCREENSAVER 0.22.1, NIRULOCK
  0.39.1).
- Tests: every test that starts helpers (Xvfb, dbus-daemon, dbus-monitor,
  fixtures) runs in a process group of its own (`tests/pgroup.sh`, with
  setsid). When the test ends, fails or is interrupted, whatever is still
  in that group is ended, so a run leaves no orphans behind. Only that
  group is signalled.
- Tests: the private session buses of `idle-app-inhibit.sh`,
  `restart-in-place.sh` and `sleep-lock.sh` run without
  `dbus-daemon --fork` (which left the test's process group); the tests
  still stop them themselves.

## 0.41.0 (2026-12-07)

Bundles NIRUBAR 0.38.0 (idle-friendly, and shows the binding mode); works
with NIRUBAR 0.37.0 and later, which then does not show the mode. Works with
the same NIRULOCK, NIRUNOTIFY and NIRULAUNCHER as 0.40.0. No earlier key,
command, config key or file format changed.

- **An idle desktop sleeps.** The window manager no longer wakes every
  second: it sleeps until the X server, a child that exits, a clock change
  or the next real deadline (wallpaper rotation, bar restart pacing, tray
  grace, restore and placement deadlines, studio and presenting checks,
  session hints) needs it, and at least once a minute. A resume or a clock
  change is noticed through a `TFD_TIMER_CANCEL_ON_SET` timer.
- **niruidle sleeps until the first step of the ladder.** Before the
  screensaver is due it sleeps until that moment (at most a minute) and
  wakes at once for a D-Bus inhibition, a changed config or `niructl idle`
  state file, and the session inhibition root property. Once the ladder
  runs (screensaver, lock, display off, proximity) it keeps its quick look.
  The proximity thread waits while no device is configured.
- Tests: `tests/session-smoke.sh` counts and stops only the bars of its
  own display; on a machine with a desktop running it counted (and tried
  to stop) the desktop's bar too.
- Idle wakeups measured in a private Xvfb: niruwm about 1 per second down
  to almost none, niruidle 5 per second down to about 0.02.
- **Device events are filtered in the kernel.** Where udev runs, the
  device event socket reads udev's broadcast with a classic BPF filter
  (libudev's own encoding) that passes only the subsystems needed (drm,
  power_supply for `niructl session`), so a noisy device (a thermal zone
  reporting every second) no longer wakes the process. Without udev, or
  when the filter is refused, the kernel's broadcast is read unfiltered as
  before. `NIRU_UEVENT_KERNEL=1` forces that. The code is `src/uevent.rs`,
  the same file in NIRUBAR, NIRUNOTIFY and NIRUWM.
- **Lock before sleep is guarded again at once after an elogind wake.**
  elogind sends `PrepareForSleep(false)` before it ends the sleep and turns
  down new sleep inhibitors for a moment. The session daemon took that for
  "logind unavailable", reconnected 5 seconds later and logged it, so a
  suspend within those seconds after a wake went ahead without the lock
  (seen on a Void guest: about 5 s after most wakes). It now asks again
  every 100 ms on the same connection, quietly, for up to 10 s; the
  inhibitor is back within about 0.1 s. systemd-logind was not affected.
- **A killed locker's readiness marker is removed.** NIRULOCK names its
  lock window in the root property `_NIRU_LOCK_READY`; when it was killed
  the window went away but the property stayed. Readers already check that
  the window is mapped, but a later window could reuse the id. The window
  manager now deletes the marker when the window it names is destroyed
  (within milliseconds; `tests/x11.rs`).
- Tests: `tests/sleep-lock.sh` covers elogind's refusal after the wake;
  `tests/vm-sleep/vm-sleep.sh` puts real Debian 13 (systemd-logind) and Void
  (elogind) guests in QEMU/KVM to sleep (S3 and hibernation) with
  niruwm-session in Xorg and checks from the kernel log that the lock is
  ready before the kernel suspends, that the inhibitor comes back after the
  wake, that a failing locker gives the critical notice, and reports that
  Void's `zzz` bypasses elogind (no lock before it). Runs on a KVM host
  without root; see the script's header.
- **Focus and swap by direction.** `focus_dir` and `swap_dir` (`niructl
  focus|swap left|right|up|down`) go to the nearest window in that
  direction and respect the layout: tiled windows by their place on the
  screen, monocle and Scroll by the window order, floating windows among
  themselves first (two floating windows trade positions). At the edge of
  a screen the focus goes on to the neighbouring screen, and a swap moves
  the window there. New default keys Super+Alt+arrow (focus) and
  Super+Alt+Shift+arrow (swap), free before.
- **Back to the previous workspace.** `tag_back` (`niructl tag back`,
  Super+Backspace, free before) shows the workspace shown before, on any
  screen. `[monitors] back_and_forth = true` (default `false`) makes the
  key of the workspace already shown go back, as i3's
  `workspace_auto_back_and_forth`.
- **Marks.** `mark_set|mark_goto|mark_swap|mark_clear X` and `niructl mark
  set|goto|swap|clear X`, `niructl mark list [--json]`. Without a letter the
  next key press gives it: Super+Alt+K then a letter marks, Super+Alt+G then
  a letter goes there (both free before). Marks are stored on the window
  (`_NIRUWM_MARK`) and survive `niructl restart-wm` and a crash.
- **Binding modes and chords.** `[[keys]]` entries take `mode = "NAME"`;
  `mode NAME` and `mode default` enter and leave a mode, Escape and Return
  always leave it, and only the mode's keys are grabbed meanwhile. A
  built-in `resize` mode (Super+Alt+R, free before) resizes with the arrows
  or H/J/K/L. `keys = "super+x t"` is a chord of up to four keys with two
  seconds for each next key. `niructl keymode NAME|default|status`. The
  mode is published in the root property `_NIRUWM_MODE`; a restart and the
  lock screen go back to the normal keys. Note: an older NIRUWM ignores
  `mode` and would bind a mode's keys (such as H) globally, so a config
  with your own mode keys should not be used with NIRUWM 0.40 or earlier.
- **resize** action (`niructl resize DIR`): a floating window 20 px at a
  time, the master and stack border on tiled layouts.
- **`niructl subscribe --json [EVENT...]`**: workspace, focus, window (new,
  close, title), monitor, layout, mode, lock, studio, frugal and present
  events as line-delimited JSON. Event driven from root and window
  properties: no polling, and no work in the window manager.
- `niructl do` answers `error: ...` when a mark action fails (a mark nobody
  has), so the command exits 1.
- A default key never shadows a key of yours: besides a `[[keys]]` entry
  on the same keys (which replaced the default before too), your chord now
  also replaces a default single key on its first key, and your single key
  a default chord that starts with it. Until now the default single key won
  and your chord was not used. A unit test keeps the new default keys off
  every key NIRUX writes into `config.toml` (Super+Alt+M is NIRUX's meeting
  check, so marks are on Super+Alt+K).
- The cheat sheet (Super+/) and `docs/KEYBINDINGS.md` list the new keys, the
  resize mode under "Binding modes" and chords as "Super+X, T".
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
