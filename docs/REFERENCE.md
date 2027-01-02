# NIRUWM reference

Detailed reference for NIRUWM's configuration and the `niructl` control
command. The [README](../README.md) has the overview; key bindings are in
[KEYBINDINGS.md](KEYBINDINGS.md) and display profiles in
[display-profiles.md](display-profiles.md).

## niructl at a glance

Run `niructl` without arguments to print the full usage line. The most used commands:

```sh
niructl reload                 # reload WM, bar and theme
niructl restart-bar
niructl restart-wm             # run the installed NIRUWM now; windows stay
niructl restart-wm --check     # exit 0 when the running session can do that
niructl debug windows          # what the WM tracks about every window
niructl session-dump           # the session layout as JSON (NIRULINK handoff)
niructl handoff-place FILE     # windows about to open go where FILE says
niructl bar top|bottom|hide|show|toggle|cycle|status
niructl theme niru-nord
niructl themes                 # catalogue, origin and active marker
niructl theme-catalog          # the same catalogue as JSON for GUIs
niructl theme-import ~/theme.toml --id my-theme --wallpaper ~/wall.png
niructl theme-hide niru-satie  # hide a bundled theme
niructl theme-show niru-satie
niructl theme-remove my-theme  # user themes only
niructl layout show|save|NAME|columns 1|2|toggle
niructl pip toggle|corner      # picture-in-picture (Super+Alt+P, Super+Ctrl+P)
niructl timing show
niructl timing set screensaver_timeout 20
niructl storage review
niructl input status
niructl place status            # the place this network is (settings per network)
niructl input set-keyboard se
niructl input set-pointer natural on
niructl task list
niructl agent --dry-run "explain why the microphone is silent"
niructl windows rescue --dry-run
niructl urgent [--json]        # windows that asked for attention, newest last
niructl urgent focus           # go to the newest one (Super+Shift+U)
niructl reopen-closed          # the last closed window again, on its workspace (Super+Shift+T)
niructl closed [--json]        # the closed windows it would bring back, newest first
niructl tip [next]             # a NIRUX tip now (tips come by themselves once a day)
niructl tip --list|on|off|status   # every tip with your own keys; tips on or off
niructl swallow on|off|toggle|status
niructl studio on|off|toggle|status   # studio (DAW) mode for this session
niructl studio xruns [dismiss]   # the bar's xrun warning while studio mode is on; dismiss it
niructl idle status            # keep awake, and who else holds the idle ladder (with cookies)
niructl idle ignore COOKIE|APP # stop counting one program's request until it ends it
niructl present on [--pid PID]|off|status   # presenting: DND on, private bar modules hidden
niructl do tag 3               # any key action by name, like [[keys]] action
niructl do goto 1 2 0x1a00007  # screen 1 (from 0), workspace 2, that window
niructl do --list [--json]     # the actions niructl do accepts
niructl powerprofile auto      # the profile for the power source, now
niructl focus left|right|up|down   # by direction, across screens (Super+Alt+arrow)
niructl swap left|right|up|down    # trade places by direction (Super+Alt+Shift+arrow)
niructl resize left|right|up|down
niructl tag back               # the previous workspace (Super+Backspace)
niructl mark set|jump|goto|swap|clear X # marks (Super+Alt+K, Super+Alt+G, Super+Alt+Shift+K)
niructl mark list [--json]
niructl keymode resize|default # binding modes (Super+Alt+R); keymode alone prints it
niructl subscribe [--events LIST]  # hello, then line-delimited JSON events
niructl layouts [--json]       # every layout: name, label, key, icon, nirufont_icon, icon_name, description
niructl layout set NAME | next | prev
niructl layout ratio set 0.6 | master set 2 | cfact 1.5
niructl layout scroll width 1/3|1/2|2/3|full|next|prev
niructl window focus|close 0x2a00007
niructl mode list [--json] | set NAME [--minutes N] | default | status [--json]
niructl mode baseline show [--json] | save | reset
niructl dnd [on|off|toggle|status|meeting|hold] [--minutes N | --until HH:MM]   (no word: status)
niructl brightness list [--json] | set N [--display NAME|all] | up|down [--display NAME]
```

Desktop modes (NIRUWM 0.47): `mode list --json` gives each mode `name`,
`label`, `icon` (Font Awesome 4 fallback), `nirufont_icon`, `icon_name` and
`nirufont` (the Nirufont icon name: `mode-normal`, `mode-meeting`,
`mode-focus`, `eye-off`, `mode-studio`, `night-light`, `mode-present`,
`mode-game`), `description`, `active`, `takes_minutes`, `minutes` (the
mode's default time limit, 0 for none), `bar` (`full`, `quiet`, `strict`)
and `custom`. `mode status --json` and the `mode` event of `niructl
subscribe` carry `active`, `source` (`manual`, `auto:reaper`,
`auto:nirupres`, `auto:call` for meeting turned on by a call), `until` (unix seconds or null), `label`, `bar`,
`available` and `layers`. `brightness list --json` is
`[{"name":"eDP-1","kind":"backlight","percent":60,"label":"Built-in"},
{"name":"DP-1","kind":"ddc","percent":40,"label":"DELL U2720Q"}]`.
The manual choice is kept in `~/.local/state/niruwm/desktop-mode`, the
baseline in `~/.config/niruwm/mode-baseline.toml`, the DDC screens in
`$XDG_RUNTIME_DIR/niruwm/ddc-displays`.

`niructl do ACTION [ARG...]` runs one NIRUWM action with the names and
argument syntax of `[[keys]] action` (`terminal`, `browser`, `tag 3`,
`movetotag 3`, `layout monocle`, `overview`, `focusmon 1` ...), so a script or
a voice command can do what a key does. It never runs `shell`, `start` or
`quit` (a program given as text, or the end of the session): those exit with
status 2, as does any request while a lock screen holds the keyboard. Exit 0
means the window manager accepted it; 1 is an unknown action, a bad argument
or no NIRUWM 0.26 that answers. `niructl do goto MONITOR TAG [WINDOW]` focuses
screen MONITOR (counted from 0, as `_NIRUWM_MONITORS` lists them), shows
workspace TAG (from 1) there and focuses window WINDOW (decimal or 0x hex)
when given. The request travels in the `_NIRUWM_DO` property of a window
niructl creates (`_NIRUWM_COMMAND` 23); the answer comes back in its
`_NIRUWM_DO_RESULT`.

The overview (`overview`, Super+E) shows every workspace of every screen with
a thumbnail. When a screen leaves a workspace, NIRUWM scales that screen down
on the X server (XRender, longest side 384 pixels) before the windows are
hidden, and writes it as `$XDG_RUNTIME_DIR/niruwm/overview/mon<screen>-tag<N>.ppm`
(directory 0700, files 0600; nothing is written without XDG_RUNTIME_DIR). The
key refreshes the visible workspaces, writes `state.json` next to them and
opens `nirulauncher --overview`. Nothing is captured while a lock screen is
up, and every thumbnail is deleted the moment the screen locks.
`NIRUWM_OVERVIEW_TIMING=1` in the environment of niruwm logs what each capture
costs.

`niructl urgent` reads `_NIRUWM_URGENT` (a WINDOW list on the root window,
oldest request first); a window in a scratchpad is listed as `scratchpad`.
`niructl swallow` changes window swallowing for the running session only and
reports the state the window manager publishes in `_NIRUWM_SWALLOW`;
`[swallow] enabled` in config.toml is the setting for every login. A window
manager started again after a crash keeps the session's switch.

`niructl studio on` (studio or DAW mode, `[studio]` in config.toml, action
`studio_toggle`) applies, item by item and as configured: a session-scoped
idle inhibition (`_NIRU_IDLE_INHIBIT` on the root window, which NIRUIDLE 0.20
honours; the screen saver, the idle lock and display-off wait; with
`idle = false`, and while only the shield is on, NIRUIDLE 0.61 shows a plain
blank instead of NIRUSCREENSAVER unless `screensaver = true`), DND through
`niructl dnd`'s provider, stopping this display's picom (its command line is
kept), `powerprofile set performance` (`power_profile` on AC power or
without a system battery, `power_profile_battery` on battery, `keep` by
default; then, with `battery_notice = true`, one notification asks for the
charger before DND turns on, and the session daemon selects
`power_profile` when the charger is plugged in while studio mode is on,
which `off` puts back like any other change; `_NIRUWM_STUDIO_SAVED` holds
`power_wait=1` until then), and PipeWire's `clock.force-quantum` (`pipewire_quantum`, 256
by default: the record buffer; `niructl studio buffer record|play|toggle|N
[--by NAME] [--recording] [--force] [--rate HZ]|release` changes it while studio mode
is on, `pipewire_quantum_play` is the play size, a program's recording
holds it against other programs until it lets go or its process, named by `NIRUX_BUFFER_PID`, is gone, and `nirux.studio.quantum` in the same
settings marks studio mode's own value so a leftover ends with studio mode) and `clock.force-rate` (`pipewire_rate`, 0 keeps; from 0.60 also a holder's project rate: a program that names its rate with `NIRUX_BUFFER_RATE`, as NIRUDAW 1.17 does, or `--rate HZ` by hand for REAPER, gets PipeWire's rate forced to it while it holds the buffer, so a player that switched the graph to its file's 44.1 kHz cannot leave a 48 kHz project out of time; the rate before is put back when the holder lets go, is gone, or studio mode turns off, and `status` names it as `PipeWire rate: 48000 Hz for NIRUDAW's project (was PipeWire's own)`) through
`pw-metadata -n settings 0`. It never touches the CPU governor or USB power
(reaper-suite's system tuning); `on` and `status` add a note when
reaper-suite's governor service (`cpu-performance.service`,
`reaper-performance.service`, runit `reaper-governor`) keeps the governor,
and for each USB audio interface whose `power/control` is `auto`. What it changed is kept in
`_NIRUWM_STUDIO_SAVED`, the switch in `_NIRUWM_STUDIO`; both live on the root
window, so a window manager restarted after a crash keeps the mode and the X
server's end takes it away: the idle lock can never stay off after a logout.
`niructl studio off` puts back only what it changed and only where nothing
else changed it since: DND it turned on goes off, picom starts again with the
same command line unless one runs already, the previous power profile returns (with `[battery] auto_profile`, the profile of the power source instead)
unless you picked another one meanwhile, and the forced PipeWire values go
back to what they were (normally 0, PipeWire's own choice) unless they were
changed meanwhile; `--session-end` restores them too, since PipeWire can
outlive the X session. The keep-awake switch
(`niructl idle`) is separate and never touched. The session runs
`niructl studio off --session-end` at logout. With `[studio] auto_enable =
true` (the default) the first window of a `daw_classes` class (REAPER by default) turns the
mode on and closing the last one turns it off, unless you turned it on by
hand. `~/.config/picom.conf` is never edited.

While studio mode is on, the session daemon's `studio` part runs one
`pw-top -b` (with `[studio] xrun_watch = true`, the default) and reads it as
it prints, once a second. Only driver rows count (a follower's row, with `+`
before its name, repeats its driver's trouble); each driver's ERR is
compared with its previous row, so what it counted before studio mode does
not count. Xruns within `xrun_grace_seconds` (10) of the watch's first
refresh (studio mode has just switched PipeWire's quantum), or of a driver
appearing or changing its quantum or rate (a DAW opened its device with
another buffer), are left out: the switch itself drops a few blocks
(`niructl session status` shows how many were left out). More than
`xrun_limit` (3) new xruns within
`xrun_window_seconds` (30) put one warning on the root window,
`_NIRUWM_XRUNS` (text, written only when it changes): the first line
`Audio dropouts: N xruns in 30 s`, then the driver's buffer
(`DRIVER runs a buffer of 256 frames at 48000 Hz (5.3 ms).`) and advice:
twice the frames through `[studio] pipewire_quantum` or the DAW's buffer
setting; at 2048 frames or more a busy CPU or a USB hub instead; and the
power profile when it is not `performance`. NIRUBAR's `xruns` module shows
it as a warning sign with the text in its panel; it is not a notification,
so studio mode's DND does not hide it. Each later refresh with new xruns,
while still over the limit, rewrites it with the new count (one warning,
never a stack). `niructl studio xruns` prints it; `niructl studio xruns
dismiss` (or the panel's *Dismiss*) removes it, and only xruns from then
on count towards the next one. Studio mode ending removes it too, and a
session daemon that starts with studio mode off removes one left over.

### The real-time shield (0.60)

With `[studio] shield = true` (the default) studio mode also shields the
audio programs from the desktop (`src/shield.rs`). NIRUWM starts programs
as its own children, so they share the login's `session-N.scope` with
NIRUDAW and REAPER; that scope belongs to root, so a user can neither move
them into cgroups of their own nor weight them there. The shield therefore
works per thread, with plain system calls on the user's own processes:

- every desktop program of this user gets nice 10 (`setpriority` per
  thread; only a nice from 0 to 9 is raised, and only when the session's
  `RLIMIT_NICE` allows giving it back, which the audio group's
  `nice -19` limit does);
- its CPU affinity leaves out the audio core: the core NIRUDAW gives its
  audio thread (of the fast cores, the last-level cache group with the
  most, its lowest core) with every SMT sibling, only on 4 cores or more
  so the desktop keeps at least 3 CPUs (`[studio] shield_cpus`: "auto",
  "off" or a list). othala (6 cores, 12 threads): CPUs 0 and 6; studio
  (6 cores, no SMT): CPU 0. The user manager delegates only cpu, memory
  and pids, so `AllowedCPUs` (cpuset) and `IOWeight` cannot be used;
- systemd's `app.slice` (browsers put themselves there) and
  `background.slice` get CPU weight 20 instead of 100 (`systemctl --user
  set-property --runtime`), so PipeWire and WirePlumber in `session.slice`
  win against them. Without systemd (Void) this part is skipped.

Left alone: the names in `shield::EXEMPT` (PipeWire, WirePlumber, JACK,
NIRUDAW, REAPER, Wine and `*.exe`, yabridge, Carla, Ardour, Bitwig,
NIRUX's instruments and controller services, Xorg, NIRUWM, niructl, dbus)
and `[studio] shield_exempt`, any process with a SCHED_FIFO/RR/DEADLINE
thread (a JACK or PipeWire client that plays), a process with a negative
nice, and other users' processes. A program a shielded one starts later
(a browser tab, a compiler) inherits the lowered values and is recorded
with its parent's values from before. An exempt program started from a
shielded one (REAPER from a terminal) gets its own values back at the
next sweep; NIRUDAW 1.17 does it itself at start, from
`$XDG_RUNTIME_DIR/nirux-shield` (`nice=`, `reserved=`, `desktop=`), which
the shield writes while it is on. A shielded program that later gets a
real-time thread is given back.

Everything is recorded before it is changed, per thread with the value
before and the value set, in `$XDG_RUNTIME_DIR/niruwm-shield-DISPLAY.state`.
`niructl studio off` (and `--session-end` at logout) puts it back and
removes the file; a value someone changed meanwhile is left as it is. The
session daemon sweeps every 3 s while studio mode is on (new processes
only: one `/proc/PID/stat` read for the others), puts the shield back when
studio mode goes off any other way, and puts back a state file it finds at
start while studio mode is off (a crash). `niructl studio status` and
`niructl session status` show it; `niructl studio shield
status|apply|restore` works without an X display (tests, `nirux audio
check`). For tests, `NIRUWM_SHIELD_ONLY_UNDER=PID` limits it to that
process's descendants (and leaves the slices alone unless
`NIRUWM_SHIELD_SLICES=1`), `NIRUWM_SHIELD_CGROUP=DIR` uses a fake cgroup
tree and `NIRUWM_SHIELD_STATE=FILE` another state file. Tested by the
`shield` unit tests (a fake `/proc`, sysfs and cgroup tree) and
`tests/studio-shield.sh` (real processes, a private Xvfb).
pw-top
ends when studio mode ends, with the daemon (PR_SET_PDEATHSIG) and is
started again 30 s after it stops by itself. Without pw-top (no PipeWire)
nothing is watched; `niructl session status` says what the part does
(`studio: studio mode on; watching xruns (N since it turned on)`).
`niructl studio` tells the daemon through a file in
`$XDG_RUNTIME_DIR/niruwm/studio-<display>/`, so the daemon needs no root
property events.

`niructl present on` starts presenting: it remembers whether Do Not Disturb
was on, turns DND on (through the same provider as `niructl dnd`) and sets the
root property `_NIRUWM_PRESENTING` (CARDINAL 1). NIRUBAR 0.27 then hides the
modules listed in `[bar] presenting_hide` (media, notifications, agent, share,
tailscale, updates, niruxupdate, nirusec, dictation, tasks and weather by
default). `niructl present off` puts DND back as it was and deletes the
property; `niructl present status` prints `on` or `off`. With `--pid PID`
presenting ends by itself when that process ends: NIRUWM checks about once a
second and runs `niructl present off --if-pid PID`, so a presentation that
crashes never leaves DND on. A second `on` keeps the DND state the first one
found and watches the new PID. The state (watched PID and its start time, DND
before) is kept in `$XDG_RUNTIME_DIR/niruwm/presenting-<display>` (0600), so
presenting survives `niructl restart-wm`; the session runs
`niructl present off --session-end` at logout. NIRUPRES does all of this for
you when a presentation starts and ends.

A window that sets the property `_NIRUWM_KEEP_MAPPED` (CARDINAL 1, read when
the window is managed and whenever it changes) is never unmapped when NIRUWM
hides it: on another workspace, a hidden Scroll column, a hidden scratchpad
or after its screen went away it is moved outside every screen (to the right
of the whole desktop, same size) and stays mapped, so a browser sharing that
window in a video call keeps getting live frames. In every other way it is
hidden: it cannot be focused or clicked from another workspace and it is not
part of the visible layout; showing its workspace puts it back in place.
NIRUPRES's audience window sets it.

`niruthemeselector` is the graphical front end for themes: it previews
wallpaper and palette, applies through the same path and manages user imports
and hidden bundled themes. NIRUWM's theme change still owns the terminal hook,
wallpaper, bar and running-session propagation.

## Idle, screensaver and lock timing

NIRUIDLE counts idle time from real input: raw XInput 2 key, button, motion
and touch events on the root window (they arrive whatever holds a grab), plus
a pointer that moved between two polls (XTEST motion makes no raw event on
every server). Resets of the X server's own clock (`XResetScreenSaver`,
`ForceScreenSaver(Reset)`, `xset s reset`) do not hold the ladder; right after
one, niruidle waits a single poll so `niructl lock` can finish. Without
XInput 2.1 it falls back to the MIT-SCREEN-SAVER idle time.

Screensaver and lock timing live in the shared config under `[idle]`:

```toml
[idle]
screensaver_timeout = 15      # idle minutes before the screensaver
lock_after_screensaver = 5    # screensaver minutes before locking; 0 locks at screensaver_timeout
dpms_off_after_lock = 5       # minutes after locking before the display sleeps; 0 keeps it on
screensaver_timeout_battery = 15      # the same three on battery
lock_after_screensaver_battery = 2
dpms_off_after_lock_battery = 2
lock_on_lid_close = true      # docked: lock (no sleep) when the lid is closed
honor_app_inhibit = true      # programs may ask the screensaver to wait
display_wake_check = true     # NIRUWM checks the screens after a DPMS wake
```

`display_wake_check` is described under
[Screens after a DPMS wake](#screens-after-a-dpms-wake).

On battery (a laptop with no mains or USB supply online) the `_battery`
values apply; a machine without a battery always uses the first three. A
`_battery` key that is not set is the shorter of its default and the AC
value, so a shorter or zero AC value is never made longer on battery.
Plugging in or out takes effect at once, also while the screensaver or the
lock is up: a step whose new time has already passed comes at once, and
nothing already shown is taken back. The display goes off
`dpms_off_after_lock` minutes after the lock started or after the last input
at the lock screen, whichever is later, so a lock by hand (`Super+L`) gets the
same delay as the idle lock. Studio mode, presenting, desktop modes that keep
the screen awake and `niructl idle on` hold the whole ladder, also while
locked. Programs' requests hold it only while the screen is unlocked: behind
a lock (the idle lock, a lock by hand or another locker's window) the display
still goes off `dpms_off_after_lock` minutes after the lock.
NIRUIDLE passes the time of the last real input to the screensaver and the
idle lock (`NIRU_LAST_INPUT`, Unix seconds) for their AFK time.

Programs ask the screensaver to wait through the standard session bus
service `org.freedesktop.ScreenSaver` (`Inhibit(application, reason)` returns a
cookie, `UnInhibit(cookie)` ends the request; also `GetActive` and
`SimulateUserActivity`, at `/org/freedesktop/ScreenSaver` and `/ScreenSaver`).
Chromium and Helium (video, calls such as Teams in the browser), Firefox, mpv
and VLC use it. `niruidle` owns the name when no other program does; it never
takes it from another owner and logs who has it. While any request is held,
the screensaver and the idle lock wait, as with `niructl idle on`, and the
timers start again from zero when the last request ends. Once the screen is
locked a request no longer keeps the display on: it goes off
`dpms_off_after_lock` minutes after the lock as without a request (the log
says `niruidle: locked: program requests do not keep the display on`), and a
program's `SimulateUserActivity` does not count as activity behind the lock. A request
ends with `UnInhibit` or when the program leaves the bus (it exited or
crashed). The session log shows `niruidle: app inhibit on: APP (REASON)` and
`niruidle: app inhibit off: APP`; `niructl idle status` lists the current
requests as `app inhibit: APP (REASON) [cookie N]` lines after its first line
(NIRUIDLE 0.57 and later; an older one gives `app inhibit: APP (REASON)`).

One request can be ignored: `niructl idle ignore COOKIE` (or `niructl idle
ignore APP` for each current request of that program), or the row in the
bar's `awake` panel. That request stops holding the ladder until the program
ends it (`UnInhibit`, or it leaves the bus); `idle status` lists it as `app
inhibit ignored: APP (REASON) [cookie N]`, and the log says `niruidle: app
inhibit ignored until it ends`. Only that cookie: the program's next request
counts again (a new video, the next call). It is NIRUX's own method
`IgnoreInhibit(u cookie) -> b` on the interface `org.nirux.Idle` at the same
paths; anyone in the session may call it, since it can only let the screen
sleep. With nothing counting, `idle status` ends with `ignore one: niructl
idle ignore N ...` for the first request that does.

NIRUIDLE publishes who holds the ladder on the root window as
`_NIRUIDLE_HOLDERS` (UTF-8, written only when it changes, absent when
nothing holds, gone with the X server), one line per holder with tabs
between the fields: `file<TAB>UNTIL` for `niructl idle on` (Unix time, 0
without expiry), `session<TAB>HOLDER` for `_NIRU_IDLE_INHIBIT` (`studio`)
and `app<TAB>COOKIE<TAB>on|ignored<TAB>APP<TAB>REASON` for each request.
NIRUBAR's `awake` module reads it; `_NIRUIDLE_FEATURES` then includes
`holders`. `_NIRUIDLE_APP_INHIBIT` still lists the requests that count.

Be aware of what this means: a video left playing in a browser tab keeps the
screen from locking on its own, exactly as on GNOME or KDE. The bar's `awake`
module shows an eye while anything holds the ladder and names it. Locking by hand
(Super+Escape, `niructl lock`), closing the lid and suspending still lock. A
request that starts while the screen is already locked does not turn a dark
display back on, and a request held when you lock (a browser tab's video wake
lock) does not keep the locked display lit. Set `honor_app_inhibit = false` to ignore every request.
Without a session bus nothing changes: the ladder runs on its timers alone.
Requests are held by the running `niruidle`; when a restart in place replaces
it (a new version was installed), programs that held one ask again the next
time they start playing.

`niruidle` owns both timers in one process, so the ladder
active -> screensaver -> locked has a single timer on each step. `niructl timing
show` prints the effective values (AC, battery and the current source) and
`niructl timing set KEY MINUTES` changes one of them in place (`KEY` may end
in `_battery`) (comments and unrelated keys are preserved); the running
`niruidle` reloads the file within a few seconds.

`Super+Shift+Escape` is the explicit suspend shortcut. It starts NIRULOCK,
waits for the verified `_NIRU_LOCK_READY` contract, keeps the lock screen
visible for three seconds, verifies that the same lock window is still there
and only then requests suspend through the login1 API. Repeated presses are
coalesced, and unlocking during the delay cancels the request. Any other
sleep (the lid, a menu, `loginctl suspend`) is held back by the session
daemon's logind delay inhibitor until the screen is locked
(`niructl lock --reason suspend`; see [Session daemon](#session-daemon)). Every lock tells NIRULOCK why it
was started (`NIRULOCK_REASON`: `manual` for `Super+Escape`, `idle` for
NIRUIDLE, `suspend` before sleep, `script` for `niructl lock --silent` or a
non-interactive `niructl lock`), and NIRULOCK's pause music plays only for a
manual lock by default. A legacy
`~/.config/niruui/screensaver.toml` is still read for any value `[idle]` does
not set, so an older installation keeps its timing. Notifications use
NIRUNOTIFY when installed, with Dunst fallback.

## Session

Session options live in `~/.config/niruwm/session.conf`, a shell file sourced
by `niruwm-session`: `KEYBOARD_LAYOUT`, `KEYBOARD_VARIANT`,
`NOTIFICATION_PROVIDER` (`auto`, `native`, `dunst` or `external`),
`WELCOME_NOTIFICATION` (`always`, `once` or `off`), `START_DUNST`,
`START_PICOM`, `START_IDLE`, `START_SLEEP_LOCK`, `START_GESTURES` and
`START_SESSIOND` (`1` or `0`). Restart the session after changing it.

When `niru-sessiond` is installed and `START_SESSIOND` is not `0`, the
session daemon, the idle ladder, the clipboard history and the gesture bridge
run as its tasks in one process (`niru-sessiond status`). If it is missing or
does not start, they run as separate programs. If it dies during the session,
the session starts it again after 1 s, then 2 s. After a third death within
10 minutes the separate programs take over until logout, and the session log
says so.

For a TTY login, run `startx "$HOME/.local/bin/niruwm-session"` (or plain
`startx` when `.xinitrc` selects NIRUWM). The session keeps a valid login-provided
`XDG_RUNTIME_DIR`; without one it uses a private, mode-700 directory under
`${XDG_CACHE_HOME:-$HOME/.cache}/niruwm/runtime` before starting D-Bus/audio.
Startup errors and WM errors are recorded in
`${XDG_STATE_HOME:-$HOME/.local/state}/niruwm/session.log`.

### Session daemon

One small process, `niructl session`, does the session's background work
(NIRUWM 0.40.0 and later). Before, these were five helpers: the night light,
the power profile, the display and the place watchers, and a `dbus-monitor`
pipeline that locked before sleep. It runs one thread and sleeps until
something happens: kernel uevents (screens, power supply), route changes
(places), RandR, edits to `config.toml` (inotify), timers, and logind's
`PrepareForSleep`. Measured idle on a laptop fixture: 0.03 wakeups a
second and 3 MB of memory in one process, where the five helpers took 1
wakeup a second and 26 MB in 9 processes.

- **Lock before sleep.** It holds a logind delay inhibitor (`systemd-inhibit
  --list` shows `NIRU ... Lock before suspend delay`). Before any sleep it
  writes the autostart snapshot, runs `niructl lock --reason suspend`, and
  lets the sleep go only when the lock is ready. A failed lock is written to
  the session log and shown as a critical notification, and the sleep is not
  held up. It works the same with systemd-logind and with elogind (Void).
  `START_SLEEP_LOCK=0` in `session.conf` turns this part off.
- **Night light, power profile, display profiles, places, frugal mode,
  studio mode** (the charger and the xrun watch): as described in their
  sections.

`niructl session status` shows each part (`running`, `off` with why, or
`busy` when another process already does it), also written to
`$XDG_RUNTIME_DIR/niruwm/session-<display>.status`. `niructl session run
--only nightlight,power` runs some parts; `--no-sleep-lock` leaves out the
inhibitor. The session starts it, stops it at logout, and starts it again
after a restart in place when the program changed; an older session's
separate watchers are stopped then.

The old commands still work and now run the same code for one part:
`niructl nightlight watch`, `powerprofile watch`, `display watch` and
`place watch`. Each part has the lock file it had before, so a part already
run by the session daemon is not run twice (the command says so and the
session daemon tries again a minute later when it is the one left out).

### Programs that start with the session

At login `niructl autostart` starts the `[[autostart.apps]]` of `config.toml`
(unless a saved session is restored instead) and the user's XDG autostart
entries in `~/.config/autostart/*.desktop`, which tray programs such as
Nextcloud and niruprodrive write. An entry is skipped when it is `Hidden`,
`X-GNOME-Autostart-enabled=false`, not shown in NIRUWM (`OnlyShowIn`,
`NotShowIn`), its `TryExec` is missing, or its program already runs. An entry
for a program that `[[autostart.apps]]` also starts (Nextcloud or Proton Mail
Bridge listed in both) is left to `[[autostart.apps]]`, and the XDG entries
start after that list. The
system entries in `/etc/xdg/autostart` are not run: the session starts its own
helpers.

`[[autostart.apps]]` start one after the other, grouped by workspace. An app
with a `class` is waited for until its window appears (at most
`window_timeout_ms`) and moved to its workspace. After an app opened, the
next app starts only after a wait by the app's kind, so a terminal, a
browser restoring its tabs or Discord updating itself is not competing with
the next one:

| Key in `[autostart]` | Kind | Default |
| --- | --- | --- |
| `wait_terminal_ms` | terminals: niruterm, kitty, alacritty, foot, wezterm, ghostty, xterm, gnome-terminal, konsole, xfce4-terminal, tilix and others | 1000 |
| `wait_browser_ms` | browsers and web apps: helium, chromium, google-chrome, brave, vivaldi, microsoft-edge, firefox, librewolf and others, `niruwebapp` and any program with `webapp` in its name | 2000 |
| `wait_chat_ms` | Discord and its clients (vesktop, webcord, legcord, armcord) | 3000 |
| `wait_other_ms` | everything else | 0 |

The kind comes from the command's program name (the last part of its path,
`-stable`, `-browser` and `-bin` endings ignored; `env VAR=x prog` and
`flatpak run com.discordapp.Discord` are looked through), and from the
`class` when the program name says nothing (a wrapper script). One app sets
its own wait with `wait_after_ms = N` in its `[[autostart.apps]]` or
`[[recipes.apps]]` entry; `0` takes the wait away. All waits are 0 to 30000
ms. The wait counts from the window's appearance; an app whose window did
not appear within `window_timeout_ms` gets no extra wait. An app without a
`class` keeps the 250 ms spacing it always had, or its kind's wait when that
is longer. The last app of a workspace group waits the longer of its wait
and `settle_seconds` before the next group; after the last app of the whole
list nothing waits for a next one. `[[recipes]]` (`niructl recipe run NAME`)
use the same waits from `[autostart]` and no `settle_seconds`. Switching
workspace yourself during a wait stops the sequence within 50 ms, as before:
the rest of that workspace's apps still start, without waits, and later
workspaces do not.

When the machine is about to sleep, the session daemon runs `niructl autostart
snapshot`, which writes down which of these programs run
(`$XDG_RUNTIME_DIR/niruwm-autostart-<display>.before-sleep`). After the
wake-up `nirux resume-check` runs `niructl autostart revive`: a program on that
list that no longer runs died with the suspend and is started again, once at
once and once more a minute later. `niructl autostart list` shows every
program and whether it runs.

### Restart in place

`niructl restart-wm` replaces the running window manager with the installed
binary without ending the session (NIRUX runs it after `nirux update`).
NIRUWM writes its window state to
`$XDG_RUNTIME_DIR/niruwm/restart-<display>.json` (mode 600, read once by the
next manager and removed), keeps hidden windows unmapped and exits with status
75. `niruwm-session` then runs the installed session script in the same
process with the same helpers: it replaces NIRUNOTIFY, NIRUIDLE,
`niruclipboard`, `nirugestured`, NIRUSHARE and the `niructl` watchers only when
their program changed (by checksum), never the lock screen, and keeps NIRUIDLE
while the screen is locked or the screensaver is up. It then starts the new
NIRUWM, which adopts every window as it was. When that manager stops within 20
seconds, the session runs the previous one again.

- While the screen is locked, `niructl restart-wm` returns at once and the
  restart runs in the background after the unlock.
- `niructl restart-wm --check` exits 0 when the running manager and session
  can restart in place, and 3 (with a message) when they cannot: a manager or
  session from before NIRUWM 0.23.0 needs one more logout and login.
- The log says `restart in place requested`, `restart: replaced helpers: ...`
  and `restarted in place from NIRUWM X; N of M windows adopted`.
- A window its program had closed to the tray stays closed after the
  restart (0.37.17; before, it could come back on its workspace), and a tray
  popup that is up stays up.

### Tray popups and dialogs of tray programs

Qt programs (the Nextcloud client among them) open their tray popup and
their parentless dialogs as transients of a small group leader window that is
never shown. NIRUWM treats such a window like this:

- It is shown when a tray click just asked for it (NIRUBAR marks each click),
  when it is modal, or when its own program has the focus or had it in the
  last 5 seconds (a settings window opened from the tray popup).
- Otherwise it stays off the screen, and the program is asked to close it
  (`WM_DELETE_WINDOW`), so it knows the window is not shown and the next tray
  click opens it again. Before 0.37.17 the program was not told, believed the
  window was up, and later clicks did nothing.
- A popup (frameless, or kept out of the task bar) that is left behind when
  you change workspace closes the same way; a dialog stays on its workspace.
- A click on the empty desktop closes a tray popup that has the focus, like
  a click anywhere else outside it (0.37.19; before, the Nextcloud panel
  stayed up until the next tray click).
- A window that looks like a tray icon waiting for the tray (`_XEMBED_INFO`,
  icon sized, no window type, no parent) is left to the tray; if no tray
  takes it within 2 seconds it is managed like any window. Qt puts
  `_XEMBED_INFO` on every window, and 0.37.12 to 0.37.16 never showed a new
  Qt window because of it.
- `niructl debug windows` lists every managed window with its marks
  (withdrawn, hidden, orphan-popup, floating, scratchpad and more), the
  windows kept off the screen, windows waiting for a tray, the time since the
  last tray click, and stale records (always `none` unless something is
  wrong).

### Windows closed to the tray

A program that closes its window to the tray unmaps it (ICCCM: the window
is withdrawn). Since 0.37.19 NIRUWM then treats the window as gone for
everyone else, and keeps only what it needs to show it again:

- It leaves `_NET_CLIENT_LIST`, its `WM_STATE` says Withdrawn and its
  `_NET_WM_DESKTOP` is removed. NIRUBAR no longer marks its workspace as
  occupied, a window list can no longer activate it, and the overview and
  focus keys skip it. An activation request for it is ignored (it used to
  switch to the workspace the window was closed on).
- It leaves the X save-set, so it stays closed if NIRUWM crashes. Before,
  the server mapped every window closed to a tray again when the manager
  went away, and they came back as empty ghosts (niruprodrive as a black
  tile, the Nextcloud panel and settings) that their programs believed hidden.
- Shown again (a tray click, `niruprodrive show`), it is placed like a new
  window: with its parent, on the workspace its program asks for, or on the
  screen under the pointer and the workspace that screen shows, and it gets
  the focus. A rule that pins it to a workspace, a scratchpad and a sticky or
  picture-in-picture window keep their place. Before, it came back on the
  workspace it was closed on, out of sight, or its activation switched you
  there.
- Moving the pointer onto another screen updates `_NET_CURRENT_DESKTOP` at
  once, also when that screen is empty, so a window a program opens "where
  you are" opens on that screen.

### NIRUX hooks: what's new and after sleep

When `nirux` is in PATH, NIRUWM starts two NIRUX commands itself, detached,
with no output in the session:

- `nirux whats-new --notify`, once, about 8 seconds after a fresh session
  start (after NIRUNOTIFY is up). Not after a restart in place or a crash
  restart. nirux decides whether a notice is shown.
- `nirux resume-check --notify`, 3 seconds after NIRUWM notices that the
  machine slept, at most once a minute. Sleep is noticed on the event loop's
  one-second tick: CLOCK_BOOTTIME minus CLOCK_MONOTONIC (the time spent
  suspended) grows by more than 5 seconds. It also runs while the screen is
  locked, so the network can come back before you unlock; NIRUNOTIFY keeps
  notices off the lock screen.

Without `nirux` nothing is started and nothing is reported.

### Session handoff (NIRULINK)

`nirux handoff HOST` (NIRULINK) rebuilds the session of another machine
here. NIRUWM gives it two requests (`_NIRUWM_COMMAND` 25 and 26, announced by
`_NIRUWM_HANDOFF_CONTROL` = 1 on the check window, NIRUWM 0.39.0):

- `niructl session-dump` prints the session as JSON (`"v": 1`): every screen
  (name, rectangle, shown workspace, layout, master ratio and count per
  workspace), the focused screen and window, and every window that is a
  program of its own (not a scratchpad, dialog, swallowed terminal or
  withdrawn window) with its class, instance, title, process id, command
  line, executable, `.desktop` id where the launcher set
  `GIO_LAUNCHED_DESKTOP_FILE`, screen, workspace, floating, fullscreen,
  sticky, focus, rectangle relative to its screen and its order on the
  workspace.
- `niructl handoff-place FILE` (or `-` for standard input) registers pending
  placements:

  ```json
  {"v":1,"timeout_ms":10000,
   "placements":[{"pid":4242,"class":"XTerm","instance":"xterm","monitor":0,
                  "tag":2,"floating":true,"fullscreen":false,
                  "geometry":{"x":100,"y":120,"w":400,"h":300},"focused":false}],
   "view":[{"monitor":0,"tag":2}],"focus_monitor":0}
  ```

  A window that maps takes the placement with its `_NET_WM_PID`, or else the
  oldest one whose class (any case) and instance match. It opens directly on
  that screen and workspace, floating at that rectangle (kept on the screen)
  or fullscreen, without a move after mapping. Dialogs and scratchpads never
  take a placement. When the last placement is used, or after the timeout
  (10 s by default, at most 60 s), the `view` workspaces are shown and the
  window marked `focused` gets the focus. Unknown fields are ignored. The
  answer is `ok N` (placements accepted) or an error.

With no placement pending, nothing changes: a window opens as it always did,
and the expiry check rides on the existing one-second tick.

`niruwm-session` starts `nirulink serve` with the other session helpers when
NIRULINK is installed, stops it at logout and replaces it after a restart in
place when its program changed. The service listens only on the Tailscale
addresses and only once a machine is paired (`nirulink trust HOST`).

## Theme wallpapers

`niructl wallpaper status` shows the configured theme, resolved theme image and
whether wallpaper following is disabled, overridden by a single file, or missing
an asset. Image setter failures are reported in the session log. NIRUX installs
`feh` and the theme images; localized XDG Pictures paths are supported.

A config without a `[wallpaper]` section uses the built-in `enabled = false`
default, so theme wallpapers never change while the bar still follows the theme.
NIRUWM says so in the session log, and `niructl theme NAME` repairs such a file:
missing sections are restored from `config.example.toml`, the previous file is
kept as `config.toml.bak`, and a file that is not valid TOML is refused instead
of overwritten. The repair works without an X server, so it also applies from a
TTY or over ssh.

Selecting a file with `niructl wallpaper set PATH` keeps that file across theme
changes. To explicitly return to theme wallpapers:

```sh
niructl wallpaper follow-theme on
niructl theme niru-nord
```

This enables wallpapers and changes a single-file override to fixed mode; the
manual file remains in the config for `niructl wallpaper mode single`.

`niructl wallpaper status-json` reports the same settings as one JSON document
together with `planned` (what each screen will show) and `rendered` (what the
running session actually set, or `null` when no window manager is running).
NIRUWM publishes the rendered result on `_NIRUWM_WALLPAPER_STATE`, so a
configuration is never reported as a displayed picture.

## Directions, back-and-forth, marks and binding modes

These came in NIRUWM 0.41. Every one is a `[[keys]]` action, a
`niructl do` action and a short `niructl` command. None of them changed an
earlier key: the new default keys below were free before.

### Focus and swap by direction

`niructl focus left|right|up|down` (action `focus_dir DIR`) moves the focus to
the nearest window in that direction on the screen; `niructl swap DIR`
(action `swap_dir DIR`) makes the focused window trade places with it. The
nearest window is the one whose rectangle overlaps the focused window across
the direction and is closest along it; the centre distance breaks ties.

- Tiled layouts go by what is on the screen: from the master, right is the
  stack; in the stack, up and down go through it.
- Monocle and Scroll go by the window order: left and right step through
  the windows, up and down do the same. Swap moves the window one place.
- Floating windows: from a floating window the floating windows come first.
  Two floating windows that swap trade their positions and keep their
  sizes.
- At the edge of a screen the focus goes to the neighbouring screen in that
  direction: to its fullscreen window or shown scratchpad if there is one,
  else the window nearest the edge it comes in at (in monocle: the window
  shown there). Swap at the edge moves the window to that screen, as the
  first tile when it comes in from the left or top and the last from the
  right or bottom, and the focus goes with it.
- Scratchpads, picture-in-picture, fullscreen and hidden windows are never
  reached by direction.

`niructl resize DIR` (action `resize DIR`) makes a floating window 20 px
narrower, wider, shorter or taller; on a tiled layout left and right move the
border between master and stack by 0.05. It does nothing in monocle and
Scroll.

Default keys (free before 0.41): Super+Alt+arrow focuses, Super+Alt+Shift+arrow
swaps. Arrows are used because Super+H/J/K/L already have their meanings.

### Back to the previous workspace

`niructl tag back` (also `workspace back`, action `tag_back`, default key
Super+Backspace) shows the workspace that was shown before, on whichever
screen it is, and focuses that screen. Pressed again it goes back.

With `[monitors] back_and_forth = true` (default `false`) the key of the
workspace already shown goes back to the previous one, as i3's
`workspace_auto_back_and_forth`: Super+3 twice is a quick switch. This also
holds for `niructl tag N` and the bar's workspace cells.

### Marks

A mark is one letter or digit (`a` to `z`, `0` to `9`) on one window, as in
vim and i3.

```sh
niructl mark set a        # the focused window gets mark a (taken from any other)
niructl mark goto a       # go to it: its screen, its workspace, the focus
niructl mark jump a       # the same (i3's name)
niructl mark swap a       # it trades places with the focused window
niructl mark clear a      # remove mark a; without a letter: the focused window's
niructl mark list [--json]
```

The actions are `mark_set X`, `mark_goto X`, `mark_swap X` and `mark_clear X`.
Without a letter, `mark_set`, `mark_goto` and `mark_swap` read it from the
next key: Super+Alt+K then a letter marks the focused window, Super+Alt+G then
a letter goes to it. While NIRUWM waits for the letter the bar's layout module
shows `[mark set]` or `[mark goto]`; Escape, any other key or four seconds end
the wait. `goto` or `swap` of a mark nobody has fails (`niructl` exits 1). Super+Alt+Shift+K removes the focused
window's mark. `niructl debug windows` ends each marked window's line with
`mark X`, and `niructl subscribe` sends a `mark` event for every change.
Ctrl+Alt+W (jump to a visible window by its label) is unchanged.

The mark is stored on the window in the `_NIRUWM_MARK` property (UTF8_STRING),
so `niructl restart-wm` and a crash keep every mark. A swap refuses
scratchpad, picture-in-picture and fullscreen windows; dialogs go with their
window.

### Binding modes

A binding mode is a set of keys that is in effect instead of the normal
ones until you leave it, as in i3. Escape or Return always leave a mode. The
built-in `resize` mode (Super+Alt+R) has:

| Key | Action |
| --- | --- |
| Left or H | `resize left` |
| Right or L | `resize right` |
| Up or K | `resize up` |
| Down or J | `resize down` |
| Escape, Return | `mode default` |

A key belongs to a mode with `mode = "NAME"` in `[[keys]]` (lowercase letters,
digits, `-` and `_`, at most 32 characters). `action = "mode NAME"` enters
it, `action = "mode default"` leaves it. A mode exists when at least one key
is bound in it; entering a mode without keys is refused.

```toml
[[keys]]
keys = "super+alt+w"
action = "mode windows"

[[keys]]
keys = "n"
action = "tag_next"
mode = "windows"

[[keys]]
keys = "q"
action = "mode default"
mode = "windows"
```

An entry with the same keys and the same mode replaces a default, so
`mode = "resize"` with `keys = "h"` changes only the resize mode's H.
`niructl keymode NAME|default` sets the mode, `niructl keymode` prints the
current one. In a mode only that mode's keys are grabbed: the normal keys
reach the focused program. Locking the screen and restarting NIRUWM (in
place or after a crash) go back to the normal keys.

The current mode is in the root property `_NIRUWM_MODE` (UTF8_STRING): empty
for the normal keys, else the mode's name, or what NIRUWM waits for
(`chord`, `resize chord`, `mark set`, `mark goto`, `mark swap`). NIRUBAR 0.38
shows it after the layout (`tile [resize]`).

### Chords

A key can be a sequence of up to four keys separated by spaces:

```toml
[[keys]]
keys = "super+x t"
action = "terminal"

[[keys]]
keys = "super+x b"
action = "browser"
```

After the first key NIRUWM takes the keyboard for the next one (the bar
shows `[chord]`). A key that continues no chord ends it and does nothing;
after two seconds without a key the chord ends too. A chord of yours that
starts with a default key replaces that default, and a single key of yours
replaces default chords that start with it, so a default never shadows
your keys. A chord that starts with another single-key binding of your own
is not used (the log says which). Chords are for the normal keys only, not inside a mode. NIRUWM
releases before 0.41 skip a chord entry with a warning.

## Event stream: niructl subscribe

`niructl subscribe [--events LIST]` writes the desktop's events to standard
output, one JSON object per line. The first line is always `hello`, the
whole state; after it one line per change. `--events workspace,tabs` writes
only those (`hello` always comes); event names as plain words work too, and
the `--json` of NIRUWM 0.41 is accepted and ignored.

The stream ends with exit status 0 when the window manager goes away,
`niructl restart-wm` included: a client starts it again and gets a fresh
`hello`. Started while no window manager runs, it waits for one.

It polls nothing. NIRUWM writes its state as JSON to the root property
`_NIRUWM_STATE` when something changed (one string compare per arrange);
`subscribe` reads it when the X server reports the change and prints the
difference. Window titles come from the windows' `_NET_WM_NAME`, followed
the same way. An idle subscriber sleeps in one blocking read.

```json
{"event":"hello","version":1,"state":{"monitors":[{"index":0,"name":"DP-1","workspace":3,"layout":"tile","master_ratio":0.55,"master_count":1,"scroll":null,"focused":true,"tabs":[]}],"focused":"0x2a00007","focused_monitor":0,"mode":{...},"windows":[...],"marks":{"a":"0x2a00007"}}}
```

| `event` | Fields |
| --- | --- |
| `hello` | `version` (1), `state`: `monitors`, `focused`, `focused_monitor`, `mode`, `windows`, `marks` |
| `workspace` | `monitor` (index from 0), `workspace` (from 1), `layout`, `name` (screen), `focused` |
| `layout` | `monitor`, `workspace`, `layout`, `master_ratio`, `master_count`, `scroll` (`{"column_width":"1/2","columns":3,...}` in Scroll, else `null`) |
| `window` | `change` (`new`, `close`, `focus`, `title`, `move`, `urgent`, `float`, `fullscreen`), `id` ("0x2a00007"), `window` (the same as a number), `class`, `title`, `monitor`, `workspace`, `mark`, `floating`, `fullscreen`, `urgent` |
| `tabs` | `monitor`, `workspace`, `layout`, `windows`: `id`, `class`, `title`, `focused`, `visible`; `[]` when the layout is no longer monocle or deck |
| `mark` | `mark`, `id` (`null` when the mark was removed) |
| `mode` | `active`, `source` (`manual` or `auto:<reason>`, such as `auto:reaper`), `until` (Unix seconds or `null`), `available`, `layers` (every mode in effect, the active one first) |
| `focus` | `id`, `window`, `class`, `title` (as before 0.43) |
| `monitor` | `monitors`: `index`, `name`, `x`, `y`, `width`, `height`, `workspaces` |
| `binding_mode` | `mode`: `default`, a binding mode, or what NIRUWM waits for (was `mode` before 0.43) |
| `lock` | `locked` |
| `studio`, `frugal`, `present` | `on` |

Tabs are the windows a monocle workspace shows one at a time, and in deck
the stack beside the master (the master is not a tab). `visible` is the one
on top. Super+J and Super+K (the focus keys) go to the next and the previous
tab; a bar module can call `niructl window focus ID`.

```sh
niructl subscribe --events workspace | while read -r line; do
  printf '%s\n' "$line" | jq -r 'select(.event=="workspace") | "\(.monitor): \(.workspace)"'
done
```

New fields may be added; existing ones keep their meaning.

## Layouts per workspace

A layout belongs to one workspace on one screen. Changing it there leaves
every other workspace, on every screen, exactly as it was, and every workspace
starts tiled until you change it:

```sh
niructl layout show          # the layouts stored in the config
niructl layout monocle       # this workspace only
niructl layout save          # write the current ones to the file
```

`Super+T/Y/M/C/U/F` set the focused workspace's layout; `Super+Ctrl+S` selects
Scroll, `Super+Ctrl+B` bstack, `Super+Ctrl+Shift+B` bstack-horizontal,
`Super+Ctrl+D` deck, `Super+Ctrl+G` grid, `Super+Ctrl+Shift+G` gaplessgrid,
`Super+Ctrl+E` fibonacci, and `Super+Ctrl+period` / `comma` cycle through all
thirteen (`niructl layouts` lists them). The choice is
written to `[monitors] layouts` at once, so it survives a crash as well as a
logout, and it comes back after the next login. A screen can override the common
list in its own `[[monitors.profiles]]` entry with `layouts = [...]`.

Master ratio (`Super+H/L`) and master count (`Super+I/D`) are also per
workspace. They are stored beside the layout as `master_ratios` and `nmasters`,
so changing one workspace never resizes another. The top-level `master_ratio`
is the default for new workspaces, not a live global override.

| Layout | Shape |
| --- | --- |
| tile | masters left, the stack right |
| left | masters right, the stack left |
| bstack | masters on top, the stack side by side below |
| bstack-horizontal | masters on top, the stack in rows below |
| monocle | one window at a time, full size (tabs) |
| deck | masters left, the stack on top of each other right (tabs) |
| centered | masters in the middle, the stack on both sides |
| centeredfloat | masters floating in the middle |
| grid | equal cells, rows and columns |
| gaplessgrid | a grid whose last columns take the space of missing cells |
| fibonacci | a spiral |
| floating | no tiling |
| scroll | columns on a strip wider than the screen |

**cfacts.** In tile, left, bstack, bstack-horizontal and deck each window
in the stack (and among several masters) has a size weight from 0.25 to 4,
1 by default: Super+Shift+L grows the focused window by 0.25, Super+Shift+H
shrinks it, Super+Shift+O resets it (`niructl layout cfact 1.5`, `do cfact
+0.25`). Equal weights give exactly the old geometry. The weight is stored on
the window (`_NIRUWM_TILE`), so restart-wm keeps it.

**Scroll.** Windows sit in columns on a strip; the view shows what fits and
glides to the focused column (`[scroll] animation_ms`, default 160, 0
jumps). Each column is 1/3, 1/2, 2/3 or the full width of the screen:
Super+Ctrl+W takes the next width for the focused column, Super+Ctrl+Shift+W
the previous one (`niructl layout scroll width 2/3`). A column holds one or
more windows, one above the other: Super+Ctrl+I takes the first window of
the next column into the focused one (in the last column, the window joins
the column on its left), Super+Ctrl+X puts the focused window in a column of
its own. Super+Alt+Left/Right go from column to column and Super+Alt+Up/Down
within one; with Shift they move the column (left, right) or the window in
its column (up, down). Super+Ctrl+Shift+C centres the focused column once;
`[scroll] center = "always"` keeps it centred.

The default is unchanged: columns of half the width, two on the screen.
Super+Ctrl+Shift+S (`niructl layout columns 1|2|toggle`) switches the
default width of the workspace between 1/2 and full and clears the widths
chosen per column. Columns, their widths and the view are kept by
restart-wm (`_NIRUWM_TILE` on each window, the offset in the restart
state). Off-screen columns stay managed, in the window switcher and in
`_NET_CLIENT_LIST`; activating one brings its column into view.

The Super+E overview draws a Scroll workspace as a strip of all its
columns. Off-screen columns are unmapped, so the X server keeps no picture
of them: the overview state (`state.json`, `tags[].scroll.columns[]` with
`x`, `width`, `preset`, `visible` and `windows`) marks them `visible:
false`, and the overview shows a labelled placeholder (class and title) for
each.

One tiled window on a workspace, and every window in monocle, fills the
work area without gap or border (`smart_gaps = true`, the default). Set
`smart_gaps = false` at the top of `config.toml` to keep the gap and the
border for it too. Floating windows and scratchpads are never affected.

## Picture-in-picture

`Super+Alt+P` (`niructl pip toggle`) makes the focused window small and
floating in a corner of its screen, on every workspace of that screen, above
the other windows. Its width is `[pip] size` percent of the screen width
(default 25, 10 to 60) and the height follows the window's own shape (16:9
when it has none). It sits in `[pip] corner` (`bottom-right`, `bottom-left`,
`top-right` or `top-left`), clear of the bar and `gap` pixels (at least 8)
from the edges. `Super+Ctrl+P` (`niructl pip corner`) moves it to the next
corner, clockwise; the focused PiP window, or else the newest one on the
focused screen. Pressing `Super+Alt+P` on it again puts the window back as it
was, tiled or floating with its old size, on the workspace that is showing.

A workspace switch never gives the keyboard to a PiP window; click it to
type into it. It can still be moved and resized with Super and the mouse. The
state is kept on the window (`_NIRUWM_PIP`), so it stays in its corner over
`niructl restart-wm` and a restart after a crash, and can still be put back.

With `[pip] auto = true` (the default) a browser's own picture-in-picture
window goes to the corner by itself, without taking the focus from the page:
the PiP button in YouTube's player (or right-click twice on a video and
choose Picture in picture) in Helium, Chromium, Brave, Chrome, Vivaldi or
Edge, and Firefox's Picture-in-Picture. Chromium-based browsers are
recognised by what they ask for (always on top, on every workspace), so it
works in any language; the window title ("Picture in picture", "Bild-i-bild",
"Picture-in-Picture" and a few more) and Firefox's window role are also
checked. When the browser resizes it to the video, the shape is kept and the
size and corner stay NIRUWM's.

```toml
[pip]
size = 25
corner = "bottom-right"
auto = true
```

## More than one screen

Every connected screen is set separately, at its own geometry (for example
`1080x1920+1600+0` for a portrait screen to the right of a laptop panel). The
common settings apply to every screen that has no entry of its own:

```sh
niructl wallpaper output list                  # screens with source, mode and scale
niructl wallpaper output set DP-1 image PATH   # this screen's own picture
niructl wallpaper output set DP-1 scale fit
niructl wallpaper output set DP-1 mode theme   # follow the theme on this screen
niructl wallpaper output reset DP-1            # inherit the common settings
```

`[[wallpaper.outputs]]` entries are keyed by RandR output name, kept while a
screen is unplugged and reused when it returns to the same port. A change is
written with comments, permissions and unrelated keys preserved, then checked
against the configuration rules; a rejected reload restores the previous file
unless someone edited it meanwhile. The setter is `feh` (without writing
`~/.fehbg`), then `hsetroot`, `nitrogen` or `xwallpaper`; a screen whose theme
has no picture is painted with the theme's background colour.

### Turning a screen and saving a layout

A screen mounted upside down or standing on its side is turned on its own:

```sh
niructl display rotate DisplayPort-5 inverted   # normal, left, right, inverted
```

Once the screens look right, the arrangement is saved as a profile. A profile
stores every active screen with its mode, position, rotation and which one is
primary, so a laptop-and-desk setup can be switched in one command:

```sh
niructl display save Desk                     # the layout as it is now
niructl display list                          # saved profiles
niructl display preview Desk 15               # try it; keeps or reverts after 15s
niructl display keep                          # confirm during a preview
niructl display apply Desk                    # switch without a countdown
niructl display auto                          # side by side, preferred modes
```

A failed switch puts the previous layout back. Profiles live in
`~/.config/niruwm/displays.toml`;
[`displays.example.toml`](https://github.com/nirucon/nirux/blob/main/displays.example.toml)
in the NIRUX repository shows the file format, and the launcher lists the same profiles under
Displays. Each output can record a refresh rate, and old profiles without one
keep xrandr's choice for the selected mode.

An opt-in startup profile is applied once by `niruwm-session` before the WM
reads the monitor layout:

```sh
niructl display startup show
niructl display startup set Desk
niructl display startup off
niructl display startup apply   # what the session runs at login
```

A missing profile or output leaves the current connected screens usable and
logs why the profile was skipped.

Since 0.40 the screens come from RandR 1.5 monitors (`GetMonitors`): two
outputs that mirror each other are one screen with one bar and one set of
workspaces, and `xrandr --setmonitor` can split one wide output into two
screens. An X server without RandR 1.5 is read from its CRTCs as before. The
window manager starts one `nirubar --all-monitors` process that draws the bar
on every screen and follows screens as they come and go; with a NIRUBAR older
than 0.37 it starts one bar per screen, as before.

Since 0.17 a saved profile also records which physical screen each entry is
(make, model and serial from the EDID). It therefore follows its screens when
connector names such as `DP-1` and `DP-2` swap or a dock port changes.
Profiles saved earlier keep matching by connector; saving one again upgrades
it.

Automatic switching is off by default. When it is on, the session's display
watcher applies the right layout whenever screens are plugged in or out or
the laptop lid closes:

- a profile that fits the connected screens exactly;
- otherwise the layout those screens had last time;
- otherwise the current layout with the new screens added to the right.

A closed lid turns the built-in screen off while another screen is
connected, and the session is never left dark. Every change shows a short
notification. The watcher waits for RandR and kernel events instead of
polling.

```sh
niructl display automatic on|off|status [--json]|run
niructl display doctor [--json]   # what fits, what is missing and why
niructl display doctor --fix      # upgrade profiles saved before 0.17 (backup first)
```

See [docs/display-profiles.md](docs/display-profiles.md) for the matching
rules, the lid, verification and retries, the state files and the limits.

### Screens after a DPMS wake

A screen behind a dock (DisplayPort MST, outputs named like `DP-1-1`) can
stay black after the display comes back from DPMS off, although
`xset q` says "Monitor is On"; powering the screen off and on brings it
back. Since 0.54 NIRUWM looks at every screen 3 seconds after each wake: a
`dpms force on` from NIRUIDLE, the wake X does by itself on input after a
DPMS timeout (both through the DPMS 1.2 `InfoNotify` event, X.Org 21.1 and
later), and a resume from sleep.

For each screen X drives it reads RandR's `link-status` and, through the
RandR `CONNECTOR_ID`, the kernel connector in `/sys/class/drm` (`status`,
`enabled`, `dpms`, `edid`), and writes one line to the session log:

```text
niruwm: display wake: DP-1-1 (card0-DP-5): connected, enabled, dpms On, EDID 256 bytes, link-status Good
```

A screen counts as not awake when `link-status` is Bad, or when the kernel
connector is disconnected, has no encoder, is not DPMS On or has no EDID
while X still shows the screen. Such a screen is re-set once: its CRTC is
turned off and on again with the same mode, position, rotation and outputs
(a full modeset with new link training, the kernel's answer to a Bad link),
with the server grabbed so no program sees the screen missing. A second
look 3 seconds later only reports; there is at most one re-set per wake. A
screen that woke is never touched, so normal screens do not flicker.

```toml
[idle]
display_wake_check = true      # default; false (or "off") turns the check off
# display_wake_check = "mst"   # also re-set every MST screen once after each wake
```

`"mst"` is for a dock whose screen stays black although every value above
looks right (the sink did not wake and the kernel cannot tell): every
`DP-n-m` screen then blanks for a moment after each wake and comes back.
Without DPMS 1.2 the session log says so once, and only a resume from
sleep is checked.

## Places: settings that follow the network

A place is a network you come back to, told apart by its router: the router's
IPv4 address and its hardware (MAC) address, so two homes that both use
192.168.1.1 stay two places. Wifi or cable, and the wifi name, can narrow it.
Stand on the network, save it, then say what happens there:

```sh
niructl place save Office              # the network in use now (best route)
niructl place set Office dnd on        # on, off or unset
niructl place set Office display Desk  # a NIRU Display profile
niructl place set Office audio ID      # an output from niructl audio outputs
niructl place set Office link ethernet # wifi, ethernet or any
niructl place list
niructl place status [--json]          # the networks now and the place
niructl place apply                    # act on the place now
```

Commands on arrival and on leaving go in `~/.config/niruwm/places.toml`, with
`NIRUX_PLACE` set to the place's name:

```toml
[[place]]
name = "Office"
gateway = "10.0.0.1"
gateway_mac = "aa:bb:cc:dd:ee:ff"
link = "ethernet"
dnd = true
display_profile = "Desk"
on_enter = ["nirureminder --watch"]
on_leave = ["pkill -f teams"]
```

The session daemon (`niructl session`; `niructl place watch` does the same
alone) waits for route changes from the kernel (nothing is polled) and acts when the place changes: on
arrival it turns DND on or off, applies the display profile, switches the
sound output and runs `on_enter`; on leaving it runs `on_leave` and puts DND
back as it was. A login counts as arriving. When no saved place matches, the
place is left only after 20 seconds, so a wifi that drops for a moment does
not run anything twice. Each change shows a short notification. Without NetworkManager it works the same: it reads
`/proc/net/route`, `/proc/net/arp` and `iw` for the wifi name.

## Audio, Bluetooth, power and modes

`niructl` provides provider-neutral controls for audio, microphone, Bluetooth,
display profiles, power profiles, DND, diagnostics, work modes and workspace
recipes:

```sh
niructl audio status --json
niructl audio outputs --json
niructl audio sources --json
niructl audio mic-status --json
niructl audio mic-level set 30
niructl audio mic-test 5 --json
niructl bluetooth status
niructl display preview Desk 15
niructl powerprofile set balanced
niructl powerprofile auto
niructl explain
niructl mode set focus --minutes 25
niructl recipe run Development
```

Shutdown, reboot and suspend use the shared logind/elogind login1 D-Bus API
through `dbus-send`, with normal interactive authorization and inhibitor
checks. Systemd's `loginctl` does not implement elogind's power commands.
Without `dbus-send`, power actions use `systemctl` or a capability-checked
elogind `loginctl`; rejected requests are never retried through another
backend. Logout remains a `loginctl` session operation, and suspend still
requires verified screen-lock readiness.

The power profile follows the power source on laptops (`[battery]
auto_profile = true`, the default): `profile_on_battery` (`power-saver`) on
battery, `profile_on_ac` (`balanced`) on AC; `keep` or `""` leaves it alone.
Since 0.53 a `profile_on_battery` of `power-saver` waits for a low battery:
above `power_saver_below_percent` (default 30) the profile on battery is
`balanced`, below it `power-saver`, and it goes back to `balanced` at the
threshold plus 5 or on AC. 0 never uses power-saver on battery, 100 uses it
for the whole battery (the behaviour before 0.53); a battery that does not
report its charge gets power-saver. A profile set by hand holds when the
battery turns low; studio mode holds it until it ends.
The session daemon (`niructl session`; `niructl powerprofile watch` does the
same alone) does this when the computer has a battery of its own (a wireless
mouse's does not count) and power-profiles-daemon is installed; it applies the
profile at login and on every plug or unplug (kernel uevents, and a safety
look once a minute).
`niructl powerprofile set` and `next` hold until the next plug or unplug;
`niructl powerprofile auto` applies the source's profile at once. Studio
mode wins: nothing changes while it is on, and when it turns off it gives the
profile of the power source at that moment (or, with a profile set by hand,
the one it found). `niructl powerprofile status` shows `auto`, `auto_target`,
`battery_percent`, `power_saver_below_percent` and `hold`.

A desktop mode baseline (`mode-baseline.toml`) stores `power_profile =
"auto"` when the battery settings chose the active profile (0.53), so a
`niructl mode baseline save` on battery no longer keeps `power-saver` as this
computer's own. Putting the baseline back, the battery settings decide while
`auto_profile` is on, a profile set by hand holds, and an old `power-saver`
that equals `profile_on_battery` is not pinned on AC.

### Desktop modes

One engine chooses the desktop mode: `normal`, `focus`, `meeting`,
`present`, `studio` or `game`.

```sh
niructl mode list [--json]           # name, label, icon, nirufont_icon, icon_name, description, active, takes_minutes
niructl mode set focus --minutes 25  # ends by itself after 25 minutes
niructl mode set meeting
niructl mode clear                   # back to normal
niructl mode status [--json]
```

| Mode | What it does |
| --- | --- |
| focus | Do Not Disturb |
| meeting | a NIRUIO microphone and camera check (only when NIRUIO is installed), DND, the screen kept awake; NIRUBAR hides private modules |
| present | `niructl present on`: DND, private bar modules hidden, the screen kept awake |
| studio | `niructl studio on` (see Studio mode) |
| game | the performance power profile, DND, the screen kept awake |

Priority: studio turned on by a DAW window comes first (`source`
`auto:reaper`), then the mode you chose, then presenting started by
NIRUPRES (`auto:nirupres`). The others stay underneath (`layers` in the
`mode` event) and are back when the one above ends: close REAPER during a
meeting and the meeting's DND and keep-awake are there again. Nothing
fights: the mode changes DND, the session's idle inhibition and the power
profile only when no other layer holds them, records what it changed in
`_NIRUWM_MODE_SAVED`, and puts back only that, and only if nobody changed
it meanwhile. DND that was already on stays on.

Automatic meeting mode (`[modes.auto_meeting]`, NIRUWM 0.51, on by
default): NIRUWM reads NIRUBAR's PipeWire snapshot (`_NIRUBAR_AUDIO`, its
`captures` list of `{kind, app, binary}`; older bars: the `microphone` and
`camera` names) when it changes. A call app (`apps`, not `ignore`) capturing
for `start_seconds` makes meeting the manual choice with `via=call` (source
`auto:call`); only the keys meeting defines are applied, never the
microphone, and `_NIRUWM_MODE_SAVED` keeps `dnd_before`. `end_seconds` after
the call the choice before it (kept in `~/.local/state/niruwm/auto-meeting`)
comes back through `niructl mode apply --after-call`, which puts back only
what meeting changed and DND as before the call, unless DND was changed
during it. Any mode chosen meanwhile is the user's and stays; meeting,
strict, studio, present and game are left alone.

The choice lives in the root property `_NIRUWM_DESKTOP_MODE`, so
restart-wm and a crash keep it; a time limit is a timer in the window
manager. The session end runs `niructl mode clear --session-end`, which
puts everything back. `niructl studio on|off` and `niructl present on|off`
still work and count as choosing (or leaving) those modes; `niructl mode
focus [MIN]`, `mode presentation [MIN]` and `mode stop` of NIRUWM 0.42 are
forms of `mode set focus|present --minutes MIN` and `mode clear`.

### Frugal mode

On battery the session goes easy on it (`[battery] frugal = true`, the
default; it only applies to a computer with a battery of its own):

- the bar's media title stops scrolling (NIRUBAR 0.37.0 and later);
- the screensaver and the lock screen keep their full look; with their own
  `battery_saver = true` (in `screensaver.toml` or `lock.toml`, or NIRU
  Settings) the screensaver shows the still `dark` scene (NIRUSCREENSAVER
  0.22.1) and the lock screen a still scene (NIRULOCK 0.39.1);
- the compositor (picom) stops, unless `[battery] frugal_compositor = false`
  (NIRUWM 0.44): then transparency and shadows stay while the rest still
  applies. Changing the key on battery takes effect at once.

The log and the notice say exactly this: what the bar does, whether the
screensaver and lock screen turn still (only with their own battery saver)
and what happened to the compositor. A compositor the session daemon starts
again is waited for, so stopping it later leaves no `<defunct>` process.

When AC comes back everything returns, picom with the command line it had.
Studio mode wins: while it is on, picom is left to it. The session daemon
sets the root window property `_NIRUX_FRUGAL` (`"1"`) while it is on, which
the bar, screensaver and lock screen read; older versions of them simply
ignore it. `niructl frugal` shows whether it is on and why. Set `frugal =
false` under `[battery]` to keep everything as it is on battery.

### Notices: the session says what it changed

When the session daemon changes something by itself it says so once, in an
ordinary notification (app `NIRUX`, category `x-nirux.auto`, low urgency,
six seconds) with where to change it:

| Change | Says | Setting it opens |
|---|---|---|
| Frugal mode on or off with the power source | "Frugal mode on: on battery", what it switched off | `niruwm:battery.frugal` |
| The automatic power profile | "Power profile power-saver: on battery" | `niruwm:battery.auto_profile` |
| The night light's evening and morning (fixed and gradual modes) | "Night light: evening", "Night light off for the day" | `niruwm:nightlight.mode` |

Changes of one plug or unplug are one notification. The `x-nirux-open` hint
names the setting; NIRUNOTIFY offers it as a **Settings…** action that opens
`nirusettings --show ID` (other notification services show the text only).
A notice is sent only on a change, never at every look, and not for what is
already so when the daemon starts, except frugal mode at a login on battery.
While the screen is locked NIRUNOTIFY collects it in its "While you were
away" card.

```toml
[notices]
auto_changes = true   # false: change quietly (the session log still says it)
```

`NIRUCTL_NO_NOTICES=1` in the environment keeps them off too (the tests use
it).

## Night light

`[nightlight] mode` picks the schedule; the session daemon (`niructl
session`; `niructl nightlight watch` does the same alone) runs it and is the
only scheduled caller of gammastep. It sleeps until the next change is due
(a step every 30 seconds during a glide, otherwise up to an hour) and wakes
for an edit of `config.toml`, a clock change and a resume.

- `gradual` (default since 0.30.0): the evening starts at the local sunset,
  never before `not_before` (19:00), fades in from the day over 15 minutes to
  `start_temperature` (5500 K, so the start is never a sudden step), and
  glides in small steps every 30 seconds to `temperature` (3500 K), reached at
  `deepest_at` (22:00), or one hour after the start when `deepest_at` is
  sooner (a late summer sunset). The night temperature holds through the night.
  In the morning it glides back to `day_temperature` (6500 K) over 30 minutes,
  done at sunrise or `off` (07:00), whichever is earlier. A clock time before
  noon in `not_before` or `deepest_at` means after midnight. Without a sunset
  (polar day or night) `not_before` and `off` decide.
- `solar`: gammastep follows the sun between `day_temperature` and
  `temperature`.
- `fixed`: `temperature` from `on` to `off` every day.
- `manual`: no schedule; the watcher keeps running but never changes the
  gamma.

`niructl nightlight on|off|toggle` (Super+N) wins over the schedule until the
night starts or ends; `on` is `temperature`, except in gradual mode during
the night, where it is the schedule's value at that moment (at most
`start_temperature`), so switching back on continues the glide instead of
jumping to the deepest value. In gradual mode toggle switches off whenever the
screen is warmer than the day. The watcher sees an edit of
`config.toml` at once (inotify) and applies it, including a switch
between `manual` and a schedule; a file with an error keeps the last good
settings and says so in the session log. `niructl nightlight status` shows the
mode, and for gradual the night's start (with the sunset), deepest time,
morning glide, the scheduled and current temperature and any Super+N
override.

## Compositor, rules and themes

Compositor: `niructl compositor status|on|off|toggle` controls picom. Inactive
window transparency and shadows are configured in `~/.config/picom.conf`; the
toggle does not rewrite that file. A conservative starting point is
`inactive-opacity = 0.94`, `active-opacity = 1.0` and a small shadow radius.
Floating windows can opt into centered placement with a `[[rules]]` entry:
`class = "localsend"`, `floating = true`, `center = true`.

DAW windows (`[studio] daw_classes`, REAPER by default among others) and
their transients get `_NET_WM_WINDOW_OPACITY` 0xffffffff (unless a rule sets
an opacity) and `_NIRUWM_DAW` (CARDINAL 1) before they map. picom uses a
window's own opacity instead of `inactive-opacity` unless
`inactive-opacity-override = true`; NIRUX's picom.conf has
`shadow-exclude = [ "_NIRUWM_DAW = 1" ];` and the same `fade-exclude`.
`daw_opaque = false` turns this off for windows mapped after a reload.

Floating windows stack in the order they have on the screen, each dialog
above the window it belongs to; one that maps (or maps again) goes on top.
A transient or dialog at 0,0 without PPosition or USPosition is centred over
its parent (or its screen); every other position is the program's. Moving a
window to another workspace or screen takes its transients along. The
pointer entering the window that already has the focus does nothing while
the keyboard is in it or in a window inside it (a plugin editor's child), and
entering a window whose parent has a modal dialog focuses that dialog.

Themes: Niru Noir, Nord, Satie, Carl Larsson, Forest Vigil, Blood of Urdr,
Root and Stone, Blue Horizon, The Norns, Winter Nights and custom TOML files. On a theme
change or reload, `nirux-theme-hook` from `~/.local/bin` or `PATH` runs when
present; NIRUX uses it to update terminal colours.

