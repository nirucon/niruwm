# NIRUWM

Small Rust/X11 tiling window manager and session layer at the heart of the NIRUX desktop.

**Status: beta** · Part of the [NIRUX](https://github.com/nirucon/nirux) suite · [MIT License](LICENSE)

![NIRUWM](docs/screenshots/main.png)

## About

NIRUWM is the window manager of NIRUX. It is built in the spirit of
[suckless dwm](https://dwm.suckless.org/), which I used for many years, but it
is its own code and its own design, not a dwm fork or configuration.

It keeps what makes dwm pleasant: tags instead of virtual desktops, a single
plain-text configuration, keybindings as the primary interface and a codebase
small enough to read. It adds what a daily machine needs: per-monitor
workspaces, thirteen layouts, scratchpads, session save/restore, display
profiles, and the `niructl` and `niruidle` tools that the rest of the suite
(NIRUBAR, NIRU Launcher, NIRUNOTIFY, NIRULOCK and friends) builds on.

The repository also ships the session programs: `niruwm-session` (the
script the display manager starts), `niruclipboard` (clipboard history) and
`nirugestured` (touchpad gestures). NIRU Login starts this session. Since
0.37.0 the two helpers are small Rust programs instead of Python scripts, with
the same commands, the same history file and the same gestures.

## Features

- Thirteen layouts: tile, left, bstack, bstack-horizontal, monocle, deck,
  centered, centered-floating, grid, gaplessgrid, fibonacci, floating and
  Scroll. Windows in the stack have a size weight (cfacts: Super+Shift+L,
  Super+Shift+H, Super+Shift+O). Monocle and deck show their windows as tabs
  in the bar; Super+J and Super+K go through them.
- Scroll in the niri style: columns of 1/3, 1/2, 2/3 or the full width
  (Super+Ctrl+W), several windows per column (Super+Ctrl+I takes one in,
  Super+Ctrl+X puts it out), and a view that glides to the focused column.
  The default stays two half-width columns. Columns and widths survive
  restart-wm.
- Window marks as in i3: Super+Alt+K then a letter marks the window,
  Super+Alt+G then the letter jumps to it from any workspace or screen,
  Super+Alt+Shift+K removes it.
- Ten workspaces per monitor (`Super+1`…`Super+0`); layout, master ratio and
  master count are stored per workspace and survive a logout.
- Tiling, floating, fullscreen, sticky windows, gaps, master ratio/count and
  window swapping; dwm-style `Super`+drag to move and resize.
- Scratchpads: one default (`Super+Shift+S`) and nine numbered slots
  (`Super+Alt+1…9`); any window can be sent to a slot. A shown scratchpad
  stays on top until you hide it, and its dialogs (an Open or Save dialog,
  for example) stay above it and are hidden and shown with it.
- Picture-in-picture: `Super+Alt+P` puts the focused window small in a
  corner, on every workspace of its screen and above the rest, and puts it
  back as it was when pressed again; `Super+Ctrl+P` moves it to the next
  corner. A browser's own picture-in-picture window (the PiP button on
  YouTube in Helium, Chromium or Firefox) goes there by itself.
- Smart gaps: one tiled window, or monocle, fills the screen without gap or
  border (`smart_gaps = false` keeps them).
- Window swallowing, on by default: a program started from a terminal
  (`mpv`, `zathura`, `feh`, …) takes the terminal's place, and the terminal
  comes back where it was when the program closes.
- Urgency like dwm: a window that asks for attention gets the attention
  colour as its border and on its workspace cell in NIRUBAR, and
  `Super+Shift+U` goes to it.
- `Super+Shift+T` reopens the last closed window, in the directory its
  program ran in and on the workspace it was on; each press goes one further
  back through the last 10.
- A crash of the window manager does not end the session: `niruwm-session`
  starts it again, and every open window keeps its workspace and scratchpad;
  a swallowed terminal stays hidden behind its program.
- Tray programs work like on a full desktop: a tray click always opens the
  program's popup, and a dialog it opens from there shows (Qt programs such
  as the Nextcloud client included). `niructl debug windows` shows what the
  window manager knows about every window when one does not appear.
- Session handoff: `niructl session-dump` describes the open windows and
  workspaces as JSON, and pending placements put windows that are about to
  open exactly there. NIRULINK uses both for `nirux handoff HOST`.
- The desktop reloads by itself after a NIRUX update over SSH or at night
  (NIRUWM 0.52): after the next unlock, or idle, never in a meeting, in
  fullscreen or while REAPER runs (`[update] auto_reload` in
  `~/.config/nirux/update.toml`, `niructl auto-reload status`).
- Update without logging out: `niructl restart-wm` runs the installed NIRUWM
  in the same session. Every window keeps its screen, workspace, floating or
  tiled state, place in the layout and focus; each workspace keeps its layout;
  the shown scratchpad stays shown and hidden windows never flash up. The
  session helpers whose program changed (NIRUNOTIFY, NIRUIDLE, the clipboard
  and gesture daemons, NIRUSHARE, the display and night-light watchers) are
  replaced; a lock screen is never touched, and while the screen is locked
  the restart waits for the unlock. If the new manager fails at once, the
  session goes back to the previous one.
- NIRUX hooks: at the first login after a NIRUX update, `nirux whats-new
  --notify` shows what changed (once, about 8 seconds after the session
  starts, never after a restart in place). After the machine wakes from
  sleep, `nirux resume-check --notify` checks the network, Tailscale, sound
  and screens, also while the screen is locked. Without NIRUX nothing runs.
- Window rules for floating, centering, workspace, sticky and compositor opacity.
- Session save/restore, autostart and workspace recipes through `niructl`.
- Desktop modes: default, meeting, focus, strict focus, studio, evening,
  present, game and modes of your own (`niructl mode set NAME [--minutes
  N]`). Every switch starts from this computer's baseline, so modes never
  stack; the mode survives a reboot. Studio opened by a DAW comes first.
  Meeting comes on by itself while a call app uses the microphone or a
  camera, and the mode before it comes back after the call.
- Brightness for the built-in panel and, with ddcutil, external screens over
  DDC/CI (`niructl brightness list`).
- `niructl subscribe`: the desktop's state and events (workspaces, layouts,
  windows, tabs, marks, modes) as line-delimited JSON, without polling.
- Studio mode for recording (`niructl studio`): no screen saver, lock or
  popups, picom off and the performance profile while it is on, everything
  put back as it was afterwards; optionally on while REAPER is open.
- DAW windows done right: REAPER's FX and plugin windows, mixer and dialogs
  float where REAPER puts them, above REAPER, follow it to other workspaces
  and screens, stay over it in fullscreen, keep the keyboard for a plugin's
  own text fields, and are drawn opaque and without shadow under picom.
- Presenting (`niructl present on [--pid PID]|off|status`): Do Not Disturb
  on and private bar modules hidden (`[bar] presenting_hide`) while you share
  your screen, put back afterwards, also when the presenting program crashes.
  A window with `_NIRUWM_KEEP_MAPPED` stays mapped outside the screens while
  its workspace is hidden, so a video call keeps showing it. NIRUPRES uses both.
- Calendar events in the bar: the bundled NIRUBAR (0.23) shows read-only
  ICS feeds, such as Google Calendar's secret iCal address, in the clock's
  calendar (day markers, an agenda, click to open the day in the browser),
  and a reminder notification 10 minutes before each timed event
  (`remind_minutes` in `calendars.toml`, 0 is off).
  An edited `calendars.toml` takes effect by itself within seconds, or at
  once with `niructl reload`.
  See the [NIRUBAR docs](https://github.com/nirucon/nirubar/blob/main/docs/CONFIGURATION.md#calendar-events).
- Bar panels you read (calendar, weather, tasks, pulse, notifications) stay
  open until dismissed; quick panels keep `popup_timeout_seconds`. Per-panel
  overrides go in `[popup_timeout]` in `~/.config/nirubar/config.toml`, not in
  this config ([NIRUBAR docs](https://github.com/nirucon/nirubar/blob/main/docs/CONFIGURATION.md#display-and-panels)).
- Display profiles that follow screens by EDID identity, with optional
  automatic switching on hotplug and lid events. With or without it, a
  screen that is plugged in or comes back from a deep sleep without a
  picture is lit, and the session is never left with nothing lit while a
  screen is connected.
- Shared NIRU themes (ten built in, plus user themes), theme wallpapers per
  screen in two styles (each theme's artwork, or NIRUX Signature: one photo in
  every theme's colours, `niructl wallpaper style toggle`) and a theme hook for
  terminal colours.
- Native integration for notifications, DND, audio, microphone, Bluetooth,
  power profiles, brightness, night light and screenshots.
- Brightness on the eye's scale (the `brightnessctl -e` curve), with optional
  software dimming below the backlight's own floor (`[brightness]
  dim_below_floor`, on by default) that works together with the night light.
- A night light that glides: by default it starts at sunset (not before
  19:00), fades in over 15 minutes to 5500 K and warms slowly to a moderate
  3500 K by 22:00, then goes back to daylight before sunrise or 07:00. Super+N switches it by hand, and edits to
  `[nightlight]` apply within seconds.
- `niructl`: one control command for the whole suite (themes, bar, layouts,
  wallpaper, displays, audio, input, power, diagnostics, tasks and the optional
  OpenCode handoff).
- `niruidle`: idle, screensaver, lock and DPMS timing in one process without a
  separate idle daemon: active → screensaver → locked → display off.

## Requirements

- Debian, Arch or Void Linux (glibc), x86_64.
- An X11 server; NIRUWM is not a Wayland compositor.
- Runtime helpers used when present: `feh` (or `hsetroot`, `nitrogen`,
  `xwallpaper`) for wallpapers, `picom` for the compositor, `dbus-send` for
  power actions, `brightnessctl`, `xrandr`, PipeWire/PulseAudio tools.
  The default terminal is `kitty`, the default browser `brave` and the file
  manager `nirufm`; all can be changed.
- Building from source: Rust 1.75 or newer and a C linker.

NIRUX installs all runtime dependencies for you.

## Installation

### With NIRUX

NIRUWM is a core component. `nirux install` installs it together with the rest
of the suite from the pinned manifest, and `nirux update` keeps it current. See
the [NIRUX README](https://github.com/nirucon/nirux#installation).

### Standalone

To install NIRUWM and its session tools on an existing X11 system:

```sh
git clone https://github.com/nirucon/niruwm
cd niruwm
./install.sh --register-session
```

`./install.sh` downloads the released binaries (`niruwm`, `nirubar`, `niructl`,
`niruidle` and the session scripts) into `~/.local/bin`, creates
`~/.config/niruwm/config.toml` from the example and copies the bundled themes.
`--register-session` also adds `/usr/share/xsessions/niruwm.desktop` (needs
sudo), so you can choose **NIRUWM** at login. Other options:

| Option | Effect |
|---|---|
| `--build` | Build from this checkout instead of downloading (needs Rust) |
| `--check` | Verify the installed session, change nothing |
| `--prefix DIR` | Install under `DIR` instead of `~/.local` |
| `--uninstall` | Remove what this installer installed |

The standalone installer refuses to touch files that NIRUX manages; on a NIRUX
system use `nirux update`.

For a TTY login without a display manager, run
`startx "$HOME/.local/bin/niruwm-session"`.

## Usage

The most important keys (the full list is in
[docs/KEYBINDINGS.md](docs/KEYBINDINGS.md)):

| Keys | Action |
|---|---|
| `Super+Enter` | Terminal |
| `Super+P` | Application launcher |
| `Super+Shift+P` | Unified launcher: applications, windows, actions and settings |
| `Super+A` | NIRU Actions |
| `Super+V` | Clipboard history |
| `Super+/` or `Super+F1` | Keybinding cheat sheet: search, run, Ctrl+R asks what a key does. On layouts where "/" is Shift+7 (Swedish, German, …) Super+/ is the workspace 7 key, so use Super+F1 there |
| `Super+Shift+F1` | The NIRUX manual: search chapters and headings, Enter opens the section |
| `Super+.` | Emoji and symbol picker |
| `Super+O` | Find files in the home folder |
| `Super+Ctrl+C` | Pick a color from the screen (`nirushot pick`) |
| `Super+Ctrl+O` | Copy the text in a screen region (`nirushot ocr`) |
| `Alt+Tab` / `Super+grave` | Window switcher |
| `Super+E` | Overview: every workspace of every screen with a thumbnail |
| `Super+1…9`, `Super+0` | Select workspace 1…10 |
| `Super+Shift+1…9`, `Super+Shift+0` | Move window to workspace 1…10 |
| `Super+J` / `Super+K` | Next / previous window |
| `Super+T` / `Super+M` / `Super+Ctrl+S` | Tile / monocle / Scroll layout |
| `Super+Ctrl+B` / `Super+Ctrl+D` / `Super+Ctrl+G` | Bstack / deck / grid layout (with Shift: bstack-horizontal, gaplessgrid) |
| `Super+Ctrl+W` | Scroll: next column width (1/3, 1/2, 2/3, full) |
| `Super+Shift+Space` | Toggle floating |
| `Super+Shift+E` | Toggle fullscreen |
| `Super+Shift+S` | Show / hide the default scratchpad |
| `Super+Alt+S` | Toggle sticky |
| `Super+Alt+P` | Picture-in-picture on or off (small in a corner, every workspace) |
| `Super+Ctrl+P` | Picture-in-picture to the next corner |
| `Super+Alt+D` | Play the NIRUX demo (NIRUDEMO; any key ends it) |
| `Super+Alt+Z` | Start the screensaver now |
| `Super+Ctrl+R` | RETROMODE: the retro terminal (C64), open or close |
| `Super+Shift+U` | Go to the window that asked for attention (urgent) |
| `Super+Shift+T` | Reopen the last closed window on its workspace |
| `Super+Escape` | Lock |
| `Super+Q` | Close window |
| `Super+R` | Reload configuration |
| `Super+Ctrl+Shift+Q` | Log out |

`niructl` controls the running session from scripts and the terminal:

```sh
niructl reload                       # reload WM, bar and theme
niructl keys --json                  # every key in effect, with words (the cheat sheet)
niructl keys run super+t             # run what a key is bound to
niructl theme niru-nord              # switch theme
niructl layout set monocle           # this workspace only (niructl layouts lists all)
niructl layout scroll width 2/3      # the focused Scroll column
niructl mode set focus --minutes 25  # a desktop mode; mode list, mode default
niructl brightness list --json       # every screen with a brightness (panel, DDC)
niructl kvm setup                    # the monitor's KVM: learn this computer's input
niructl kvm switch 2                 # the monitor to input 2 (Super+Ctrl+Alt+2)
niructl mark jump a                  # go to the window marked a
niructl subscribe --events workspace,layout   # hello, then one JSON line per change
niructl scratchpad 2 toggle
niructl urgent                       # windows that asked for attention; `urgent focus` goes there
niructl swallow off                  # window swallowing for this session (on|off|toggle|status)
niructl studio on                    # studio mode: no saver/lock/popups, picom off, performance
niructl present on --pid 1234        # presenting until process 1234 ends: DND on, private bar modules hidden
niructl do tag 3                     # any key action by name (niructl do --list); never shell, start or quit
niructl powerprofile auto            # the power profile for battery or AC, now
niructl bar bottom
niructl display save Desk            # save the current screen layout
niructl display apply Desk
niructl timing set screensaver_timeout 20
niructl config set idle.lock_after_screensaver 5   # any key; comments kept, checked before writing
niructl proximity set "Pixel 8"     # lock when the phone leaves Bluetooth reach
niructl explain                      # what is going on with this session
niructl lock                         # lock: manual in a terminal, silent from scripts/SSH
niructl lock --silent                # lock without NIRULOCK pause music (rollouts, scripts)
niructl lock --manual                # lock as if by hand (pause music may play)
```

NIRULOCK (0.25+) plays its optional pause music only for a manual lock.
Each caller tells it why it locks, through `NIRULOCK_REASON` (an older
NIRULOCK ignores it and locks as before): `Super+Escape` and the launcher's
lock actions are `manual`; NIRUIDLE is `idle`; the lock before suspend,
`Super+Shift+Escape` and `niructl suspend` are `suspend`. Plain `niructl lock`
is `manual` when typed in a terminal (stdin is a TTY) and `script` otherwise,
so an SSH command, cron job or script never starts music; `--manual`,
`--silent` (`script`) and `--reason manual|idle|suspend|script|session` say it
explicitly. A wrong option never prevents the lock: niructl warns and locks
silently.

The program itself has a few diagnostic options:

```sh
niruwm --check-config     # validate config.toml without applying it
niruwm --reset-config     # restore the full example; keeps a .niruwm-backup copy
niructl config history    # every working version (~/.local/state/niruwm/config-history, last 30)
niructl config undo       # back one version, with a diff and a question first
niructl config diff       # only what differs from the defaults
niructl config reset bar  # one section (or a key such as bar.modules) back to the defaults
niruwm --doctor
niruwm --dump-config
niruwm --version
```

See [docs/REFERENCE.md](docs/REFERENCE.md) for the complete `niructl`
reference: themes, wallpapers per screen, layouts, displays, audio, input,
power and the compositor.

## Configuration

Everything lives in one file, `~/.config/niruwm/config.toml` (XDG paths are
respected), shared by NIRUWM, NIRUBAR, `niruidle` and `niructl`. Start from
the fully commented [config.example.toml](config.example.toml). An unknown key
is rejected, so a typo is visible instead of silent; an invalid file keeps the
previous settings in effect.

| Section | Contents |
|---|---|
| top level | `theme`, `gap`, `border_width`, `bar_height`, `master_ratio`, `terminal`, `browser`, `launcher`, `font_size`, weather coordinates |
| `[wallpaper]`, `[[wallpaper.outputs]]` | Theme wallpapers (Art or Signature style), single file, scale, rotation, per-screen pictures |
| `[autostart]`, `[[recipes]]` | Programs started at login (also the user's `~/.config/autostart` entries), workspace recipes; `wait_terminal_ms`, `wait_browser_ms`, `wait_chat_ms`, `wait_other_ms` (default 1000, 2000, 3000 and 0) wait after an app of that kind opened before the next starts, `wait_after_ms` on one app overrides it |
| `[nightlight]`, `[brightness]` | Night light and brightness |
| `[monitors]` | Per-workspace layouts, master ratios and counts, per-screen profiles |
| `[scroll]` | Scroll layout: `animation_ms` (`160`, 0 jumps), `center` (`never` or `always`) |
| `[idle]` | `screensaver_timeout`, `lock_after_screensaver`, `dpms_off_after_lock` (minutes, default 15, 5 and 5; `lock_after_screensaver = 0` locks at `screensaver_timeout` instead of showing the screensaver first; the display goes off that long after the lock or the last input at it, also for a lock by hand), the same three with `_battery` for a laptop on battery (default 15, 2 and 2; an unset one is never longer than the AC value; plugging in or out takes effect at once), `lock_on_lid_close`, `honor_app_inhibit` (default `true`: a browser playing a video or holding a call, mpv or VLC can pause the screensaver and the lock while unlocked; a locked screen still goes dark after `dpms_off_after_lock`; `false` ignores them; the bar's `awake` module names them, and `niructl idle ignore COOKIE` or its panel row stops one request from counting until the program ends it), `proximity_device` and `proximity_lock_after` (lock when a paired phone has been out of Bluetooth reach for that many seconds, default off and 30; `niructl proximity`), `display_wake_check` (default `true`: NIRUWM looks at every screen after a DPMS wake or a resume and re-sets, once, a screen that did not wake; `false` turns it off, `"mst"` also re-sets every DisplayPort MST screen after each wake) |
| `[bar]` | NIRUBAR modules and appearance (see the [NIRUBAR docs](https://github.com/nirucon/nirubar)) |
| `[scratchpad]`, `[[scratchpad.slot]]` | Default scratchpad command and size, `hide_on_focus_loss`, numbered slots |
| `[swallow]` | Window swallowing: `enabled` (default `true`), `terminals`, `exclude` |
| `[studio]` | Studio mode: `idle`, `dnd`, `compositor` (default `true`), `power_profile` (`performance`, on AC power), `power_profile_battery` (`keep`), `pipewire_quantum` (`256`, the record buffer; 0 keeps), `pipewire_quantum_play` (`0`: the same), `daw_buffer` (`true`), `pipewire_rate` (`0`, keeps), `auto_enable` (`true`), `daw_classes` (REAPER, Bitwig Studio, Ardour, Carla, Qtractor, Renoise, LMMS, Zrythm, nirudaw, ml-studio), `daw_opaque` (`true`: DAW and plugin windows opaque and without shadow), `battery_notice` (`true`), `xrun_watch` (`true`), `xrun_limit` (`3`), `xrun_window_seconds` (`30`), `xrun_grace_seconds` (`10`) |
| `[[rules]]` | Window rules: `class`, `workspace` (counted from 0), `floating`, `center`, `sticky`, opacity |
| `[[keys]]` | Key bindings; an entry with the same keys replaces a default, `action = "unbind"` removes one; an optional `description` is shown in the cheat sheet |

### Scratchpads and focus

A shown scratchpad stays on top of everything on its screen until you hide it
with its key (or `niructl scratchpad`). When the mouse moves onto another
window, that window gets the keyboard focus as usual, but the scratchpad stays
visible above it. If you prefer a scratchpad that hides itself as soon as
another window gets the focus, set this in `[scratchpad]`:

```toml
[scratchpad]
hide_on_focus_loss = true   # default: false
```

A dialog that belongs to a scratchpad does not count as another window: the
scratchpad stays open while its dialog has the focus.

### Window swallowing and urgency

When a terminal starts a program that opens a window, the window takes the
terminal's place: same workspace, same position in the tiling order, the
terminal's size when it floats. The terminal is hidden until the window
closes, then it comes back in place with the focus. Terminals are recognised
by window class, the program by its process (`_NET_WM_PID`, or the X server's
client PID), whose parent chain must lead to the terminal. Dialogs,
scratchpads, windows a rule sends to a workspace, other terminals and the
classes in `exclude` never swallow. Swallowing is on when `[swallow]` is
absent; `niructl swallow off` turns it off until the next login:

```toml
[swallow]
enabled = true                       # default
# terminals = ["kitty", "XTerm"]     # replaces the built-in list
# exclude = ["firefox", "mpv"]       # replaces the built-in list
```

A window that sets the ICCCM urgency hint or `_NET_WM_STATE_DEMANDS_ATTENTION`
(a terminal bell, a chat message) is marked unless it has the focus: its
border and its workspace cell in NIRUBAR take the theme's attention colour.
`Super+Shift+U` (or `niructl urgent focus`) goes to the most recent one,
switching screen and workspace or showing its scratchpad; the focus clears
the mark. Activation requests (`_NET_ACTIVE_WINDOW`) from pagers, window
switchers and notifications are always honoured, so they never need a mark.

### Tips

At the first login or unlock of the day NIRUWM starts `niructl tip --auto`
(90 s after a fresh login, 20 s after an unlock). When a tip is due and the
moment is quiet (unlocked, Do Not Disturb off, the default or evening desktop
mode) it shows one short NIRUX tip as a low notification from NIRUX, with
"Show more" (the manual section), "Next tip" and "Turn off tips"; otherwise it
exits and the next unlock tries again. Nothing keeps running. The tips come
from the NIRUX manual (`current/manual/tips.toml`) plus one per default key
binding, always with your own keys. `niructl tip` shows one now, `niructl tip
--list` lists them, `niructl tip on|off|status`. Settings: `[tips] enabled`
and `frequency` (daily, weekly, updates) in `~/.config/nirux/tips.toml`; the
state is `~/.local/state/nirux/tips`. Nothing leaves the machine.

### Reopening closed windows

`Super+Shift+T` (or `niructl reopen-closed`) starts the last closed window
again, like a browser's closed tab. NIRUWM remembers the last 10 closed
windows in memory: the command line of the window's program
(`/proc/PID/cmdline` through `_NET_WM_PID`), its working directory, and the
screen and workspace the window was on. The program starts in that
directory and its new window goes to that workspace, which is shown with the
window focused (matched by process, else by window class, within 10
seconds). Each press takes the next older entry, and a reopened entry is
gone from the list, so pressing twice never starts the same one twice.
`niructl closed [--json]` lists what is remembered, newest first.

Not remembered: windows without `_NET_WM_PID`, programs started through a
shell or script interpreter (`sh -c`, `python3 app.py`), dialogs,
scratchpads and NIRUX's own windows (lock, screensaver, demo, launcher, bar,
notifications and other overlays). A program that quits with several
windows open is one entry. The list survives `niructl restart-wm` and a
restart after a crash (it is kept on the root window), not a new login. It
is on when `[reopen]` is absent:

```toml
[reopen]
enabled = false   # remember nothing; Super+Shift+T does nothing
```

### Studio mode

One switch for recording sessions: `niructl studio on|off|toggle|status`
(`reapply` forces its buffer and rate again after PipeWire was restarted by
hand, as `fixaudio` does), the
`studio_toggle` key action, or *Studio mode* in the launcher. While it is on
the screen saver, idle lock and display-off wait (for this session only),
Do Not Disturb is on, picom is stopped, the power profile is `performance`
(on AC power; on battery it is left alone unless `power_profile_battery`
names one, one notification asks for the charger, and plugging it in while
studio mode is on switches to `performance` then) and PipeWire's buffer is forced to 256 frames
(`pw-metadata -n settings 0 clock.force-quantum 256`, about 5 ms at 48 kHz);
NIRUBAR shows *studio*. By default a DAW window (REAPER, Bitwig Studio,
Ardour and others) turns it on and closing the last one turns it off, so it
only costs power while you work. Off puts back exactly what it changed:
DND that was already on stays on, a compositor that was not running is not
started, a power profile or PipeWire buffer you changed meanwhile is kept,
and on a laptop the profile of the power source returns (see below). The
state lives on the X root window, so it survives a window manager restart
and ends with the session; a logout can never leave the machine without its
idle lock, and the session end also puts PipeWire's buffer back. A studio
mode you turned on by hand stays on when the DAW closes.

While studio mode is on, the session daemon reads one `pw-top -b` (PipeWire)
and counts the xruns of each audio driver. More than 3 within 30 seconds
show a warning sign in the bar (NIRUBAR's `xruns` module, not a
notification, so DND does not hide it). Its panel says how many, the buffer
in use and advice (twice the frames, `[studio] pipewire_quantum` or the
DAW's buffer setting; with a buffer of 2048 or more, look for a busy CPU or
a USB hub; and the power profile when it is not `performance`). Later
bursts update the same warning. It stays until you dismiss it (the panel's
*Dismiss*, or `niructl studio xruns dismiss`) or studio mode ends; after a
dismiss only new xruns count. `niructl studio xruns` prints it. pw-top runs
only while studio mode is on and ends with it; without pw-top nothing is
watched.

NIRUWM never touches the CPU governor, realtime limits or USB power: that is
system tuning, and reaper-suite (`reaper-suite --tune`) owns it. `studio on`
and `studio status` say when reaper-suite's governor service keeps the
governor, and when a USB audio interface may still autosuspend.

```toml
[studio]
power_profile = "performance"   # on AC power; "keep" leaves it alone
power_profile_battery = "keep"  # on battery; e.g. "balanced"
pipewire_quantum = 256          # record buffer, frames: a power of two, 16 to 8192; 0 keeps
pipewire_quantum_play = 0       # play (listen, mix) buffer; 0 = the record buffer
daw_buffer = true               # NIRUDAW's own PLAY and RECORD buffers apply
pipewire_rate = 0               # 44100, 48000, 88200, 96000, 176400, 192000; 0 keeps
auto_enable = true              # false: only niructl studio on turns it on
battery_notice = true           # on battery: one notice asking for the charger
xrun_watch = true               # warn in the bar when xruns repeat (pw-top -b)
xrun_limit = 3                  # more than this many xruns ...
xrun_window_seconds = 30        # ... within this many seconds (5 to 600)
xrun_grace_seconds = 10         # not counted right after a quantum switch (0 to 120)
```

#### The buffer: record and play size (0.59)

While studio mode is on, PipeWire's quantum is forced, so a DAW's own
buffer setting cannot win on its own. `niructl studio buffer` shows the
forced buffer (`buffer 128`, its milliseconds, who chose it, the record
and play sizes) and changes it:

```sh
niructl studio buffer            # what runs and who chose it
niructl studio buffer play       # [studio] pipewire_quantum_play, to listen and mix
niructl studio buffer record     # [studio] pipewire_quantum, to record
niructl studio buffer toggle     # one, then the other (key action studio_buffer)
niructl studio buffer 512        # any power of two, 16 to 8192
```

NIRUDAW (1.16.1) asks for its PLAY buffer, and for its RECORD buffer while
a track is armed (`--by nirudaw`, with `--recording` while it records), and
lets go at quit. A program that records holds the buffer: another
program's request gets "held: the buffer stays at 128 frames: NIRUDAW
records" (exit status 1) until the holder lets go; by hand always wins,
and `record` by hand holds it for you (REAPER) until `play` or `release`.
`daw_buffer = false` keeps `pipewire_quantum` whatever NIRUDAW asks. When
studio mode is off the command says so and the DAW's own request applies.
NIRUBAR's `buffer` module (in the default list after `xruns`) shows the
buffer while studio mode forces it, as `REC 128` or `PLAY 256`; its panel
says who decides it and switches the size, and a middle click toggles.

REAPER in JACK mode (PipeWire) records at `pipewire_quantum`; to mix at a
larger buffer run `niructl studio buffer play`, or bind the action:

```toml
[[keys]]
keys = "super+ctrl+alt+b"
action = "studio_buffer"
```

REAPER with ALSA opens the device itself and
keeps its own buffer (Options > Preferences > Audio > Device); studio mode's
buffer does not reach it.

#### REAPER and other DAWs

REAPER on Linux (SWELL on GDK) opens every FX and plugin window, the mixer,
the MIDI editor and its dialogs as top-level windows of class `REAPER`, each
one transient for the main window; a plugin's editor is a child window
inside. NIRUWM handles them like this, whether studio mode is on or not:

- The main window tiles like any window (or floats or fills the screen, as
  you choose: Super+Shift+Space floats it, Super+Shift+E is fullscreen,
  Super+M the monocle layout, or a `[[rules]]` entry).
- FX, plugin and tool windows and dialogs always float above it, at the
  place REAPER gives them: REAPER remembers where each FX window was, and
  NIRUWM never moves them. Only a message box that leaves its place to the
  window manager (at 0,0 without a position hint) is centred over REAPER.
- A new plugin window takes the focus; closing it gives the focus back to
  REAPER's main window. With a modal dialog open, the pointer over REAPER or
  one of its other windows focuses the modal dialog, so the two never take
  the focus from each other.
- The window you bring to the front stays in front: floating windows keep
  their order, and a window that is shown again comes up on top.
- They go with the main window to another workspace or screen, and stay
  above it when it is fullscreen (also in the Scroll layout).
- A plugin editor that takes the keyboard into its own child window (a text
  field) keeps it while the pointer moves within the plugin window.
- They are drawn fully opaque (`_NET_WM_WINDOW_OPACITY`, which picom uses
  instead of `inactive-opacity`) and marked `_NIRUWM_DAW = 1`, which NIRUX's
  picom.conf uses to leave out their shadow and fading:
  `shadow-exclude = [ "_NIRUWM_DAW = 1" ];`. Several translucent plugin
  windows that redraw 30 to 60 times a second over a busy DAW flickered.

`daw_classes` (REAPER, Bitwig Studio, Ardour, Carla, Qtractor, Renoise, LMMS,
Zrythm, NIRUDAW and ML Studio unless set) chooses the programs, and every window that belongs
to one counts. `daw_opaque = false` leaves them to picom's settings. Studio
mode with `compositor = true` stops picom altogether while you record, and
with `auto_enable = true` (the default) REAPER opening turns studio mode on.

### Presenting

`niructl present on` turns Do Not Disturb on (remembering whether it was on)
and sets the root property `_NIRUWM_PRESENTING`; NIRUBAR then hides the
modules in `[bar] presenting_hide` (media, notifications, agent, share,
tailscale, updates, niruxupdate, nirusec, dictation, tasks, weather). `off`
puts DND back as it was; `status` prints `on` or `off`. With `--pid PID`
presenting ends by itself within about a second of that process ending.
It survives `niructl restart-wm` and ends at logout. NIRUPRES calls it when a
presentation starts and ends.

A window that sets `_NIRUWM_KEEP_MAPPED` (CARDINAL 1) is moved outside every
screen instead of being unmapped while its workspace (or scratchpad) is
hidden, so screen sharing of that window keeps live frames. It still behaves
as hidden: no focus, not in the layout, back in place when its workspace is
shown. See [REFERENCE.md](docs/REFERENCE.md).

### Desktop modes

| Mode | What it does |
|---|---|
| `default` | This computer's own settings (`normal` and `clear` mean the same) |
| `meeting` | Only calls and reminders pop up, microphone on, balanced power, screen kept awake, a microphone and camera check |
| `focus` | Do Not Disturb, brightness 15 points down, a quiet bar |
| `strict` | Strict focus: every notification held, only the clock on the bar |
| `studio` | Studio mode (see above), Do Not Disturb, performance |
| `evening` | Night light at 2700 K, screens at 40 %, volume 10 points down |
| `present` | Presenting (see above), screen kept awake |
| `game` | Performance, Do Not Disturb, screen kept awake |

`niructl mode set NAME [--minutes N]` chooses one, `niructl mode default`
ends it, `niructl mode list --json` and `niructl mode status --json` tell the
bar, the launcher and Settings what there is (`bar` is `full`, `quiet` or
`strict`). The choice survives a restart in place and a reboot; a timed mode
ends by itself.

Every switch starts from this computer's baseline,
`~/.config/niruwm/mode-baseline.toml`: brightness per screen, night light,
volume, microphone level and mute, power profile and Do Not Disturb, whatever
this computer has. It is taken from the current settings the first time a
mode is chosen. A mode is the baseline with the mode's keys on top, so modes
never stack: meeting then evening is exactly default then evening.
`niructl mode baseline show [--json]` prints it, `save` takes it again from
the current settings and `reset` forgets it.

Strict focus can always be left: Super+Ctrl+Escape (it ends any mode),
`niructl mode default`, the bar's clock ("End strict focus") and the timer.
Nothing breaks without a bar or without NIRUNOTIFY.

#### Automatic meeting mode

While a call app (a browser with Teams, Meet or Jitsi, Zoom, Discord, Slack,
Signal ...) uses the microphone or a camera for 8 seconds, meeting mode comes
on: its Do Not Disturb, power profile and keep-awake. It never unmutes the
microphone. When the call has ended for 45 seconds, the mode before it comes
back, and Do Not Disturb as it was before the call (unless you changed it
during the call). A mode you choose during the call wins and stays; from
meeting, strict focus, studio, present or game nothing changes. DAWs, Wine
and JACK clients never count: recording in REAPER is not a meeting.

The bar's PipeWire reader (the privacy dot) publishes who captures in the
root property `_NIRUBAR_AUDIO`; NIRUWM reads it when it changes, so nothing
polls. `[modes.auto_meeting]` turns it off (`enabled = false`), sets the
delays (`start_seconds`, `end_seconds`) and replaces the app lists (`apps`,
`ignore`; each entry is a whole word of the app's name or program, in any
case, and `ignore` wins). `niructl mode status` says `auto:call` while a call
holds the meeting; the mode before it is kept in
`~/.local/state/niruwm/auto-meeting`.

`[modes.NAME]` in config.toml changes a built-in mode key by key and
`[[modes.custom]]` adds modes of your own; config.example.toml lists the keys.
DDC/CI screens appear only when ddcutil is installed (`nirux extras`, item
`ddc`) and the I2C devices are open to you; the screens are found once and
cached, never probed on a timer.

### A monitor with a built-in KVM switch

A monitor that several computers share (one on USB-C, one on DisplayPort,
the USB hub following the input) switches with a key: `Super+Ctrl+Alt+1`,
`Super+Ctrl+Alt+2`, ... set its input over DDC/CI (VCP 0x60). Run
`niructl kvm setup` once on each computer while the monitor shows it: it
finds the external screen by its EDID, lists the input values the monitor
announces, reads the input it is on now and records that value for this
computer in `~/.config/niruwm/kvm.toml` (see
[kvm.example.toml](kvm.example.toml)). The reported value wins over the
announced list, since some monitors announce other values than they take.
`--input N=VALUE:HOST` sets an input by hand, `--monitor CONNECTOR` chooses
among several screens, `--dry-run` only prints the file.

The keys are bound only when the file names a monitor, do nothing while that
monitor is not connected (one directory read, no ddcutil), and the cheat
sheet shows them only while it is. `niructl kvm list` shows the monitors,
whether they are connected and their inputs; `niructl kvm switch N|HOST`
switches from a script. `modifiers = "super+alt"` in the file gives
Super+Alt+N instead, in place of the numbered scratchpads.

### Power profile on battery and AC

On a laptop with power-profiles-daemon the power profile follows the power
source: `power-saver` on battery, `balanced` on AC, switched when you plug in
or unplug. Studio mode wins while it is on. A profile you pick by hand
(`niructl powerprofile set`, the launcher) holds until the next plug or
unplug; `niructl powerprofile auto` goes back to the automatic one.

```toml
[battery]
auto_profile = true                  # false: the profile is left alone
profile_on_battery = "power-saver"   # performance, balanced, power-saver or "keep"
profile_on_ac = "balanced"
power_saver_below_percent = 30    # power-saver only below this charge
```

On battery the laptop stays on `balanced` until the charge drops below
`power_saver_below_percent` and only then turns to `power-saver` (back to
`balanced` at 35 % or on AC), because power-saver caps the processor hard on
some laptops (2 GHz on AMD Strix Point) and the desktop lags. 100 keeps
power-saver for the whole battery, as before 0.53.

### Bar modules and the disk warning

The default bar shows `updates` (system packages that can be upgraded) and
`disk`, a red disk icon with the percentage that appears only when `/` or your
home filesystem is `disk_warn` percent full or more; clicking it opens
`nirux clean`. With NIRUX, `nirux update` keeps `[bar] modules` on the default
list, so new modules arrive by themselves (your previous file is kept for
`niructl config undo`); `follow_default_modules = false` keeps your own list.

```toml
[bar]
follow_default_modules = true   # false: nirux update never changes modules
disk_warn = 90                  # percent used (1-99) at which "disk" appears
```

The default workspace labels are numbers 1 to 10; to use icons or names, edit
`[bar] tags` using the presets commented in the example. After editing, press
`Super+R` or run `niructl reload`.

Session options (keyboard layout, notification provider, picom, idle) live in
`~/.config/niruwm/session.conf`; see
[docs/REFERENCE.md](docs/REFERENCE.md#session). Display profiles live in
`~/.config/niruwm/displays.toml`; see
[docs/display-profiles.md](docs/display-profiles.md).

## Files and paths

| Path | Purpose |
|---|---|
| `~/.config/niruwm/config.toml` | Shared configuration |
| `~/.config/niruwm/session.conf` | Session options (shell syntax) |
| `~/.config/niruwm/displays.toml` | Saved display profiles |
| `~/.config/niruwm/themes/` | Bundled copies and user themes |
| `~/.local/share/niru/keys.d/<app>.toml` | Keys other programs grab themselves, for the cheat sheet (see [KEYBINDINGS.md](docs/KEYBINDINGS.md#keys-of-other-programs-keysd)) |
| `~/.local/bin/niruwm`, `niructl`, `niruidle`, `niruwm-session`, `niruclipboard`, `nirugestured` | Programs |
| `~/.local/state/niruwm/session.log` | Session and WM log, capped at 8 MB; older lines in `session.log.1`…`.3` |
| `~/.local/state/niruwm/manifest.tsv` | Files installed by the standalone installer |
| `/usr/share/xsessions/niruwm.desktop` | Display-manager session entry |

## Troubleshooting

- **A config change did nothing.** Run `niruwm --check-config`; the error is
  also written to `~/.local/state/niruwm/session.log`.
- **The session does not start from a TTY.** Check the session log; the
  session creates a private runtime directory when the login provides none.
- **Wallpapers no longer follow the theme.** `niructl wallpaper status` shows
  why; `niructl wallpaper follow-theme on` returns to theme wallpapers, and
  `niructl theme NAME` repairs a config without a `[wallpaper]` section.
- **Windows ended up on a screen that is gone.** `niructl windows rescue`
  moves them back to a connected display.
- **A display profile does not apply.** `niructl display doctor` explains what
  matches and what is missing. `niructl display doctor --fix` upgrades
  profiles saved before 0.17 to screen identities and keeps one made for
  another monitor from being applied (it backs up `displays.toml` first).
- **The screen went back to the login screen.** The session log says why. A
  deliberate quit is logged as `quit requested ...`; a crash as `niruwm
  stopped with status N ... starting it again`. After a crash the window
  manager is started again with the open windows; only four crashes within a
  minute end the session.
- **A new version is installed but nothing changed.** Log out and back in; a
  running window manager is not replaced by an update.

## Uninstall

With NIRUX, use `nirux uninstall`. A standalone install is removed with:

```sh
./install.sh --uninstall
```

Your configuration in `~/.config/niruwm` is kept; delete it manually for a
clean slate.

## Session helpers

`niruclipboard daemon` keeps the clipboard history in
`~/.local/state/niru/clipboard.json` (200 entries of at most 64 KiB, mode
0600, nothing that looks like a password, token or private key). It no longer
asks `xclip` every 0.75 s: X tells it when the clipboard owner changes
(XFixes), and it reads the new text then. `niruclipboard list`, `copy ID`
(served by a small background process until another program takes the
clipboard, like `xclip -i`) and `clear` work as before; files written by the
Python version open unchanged.

`nirugestured` still lets libinput recognise the swipes (three fingers left
or right: previous or next workspace; four fingers up: the overview), but it
runs `libinput debug-events` only on touchpads. Without one (a desktop) it
sleeps on inotify for `/dev/input` until a touchpad appears, and it switches
workspaces with the EWMH message itself instead of starting `xdotool`.

Measured on othala in a private Xvfb, one minute idle:

| Helper | Before (Python) | After (Rust 0.37.0) |
| --- | --- | --- |
| `niruclipboard daemon` | 0.4 % CPU (0.75 % in the real session, with `xclip` every 0.75 s), 12.6 MB | 0.0 % CPU, 0.7 MB |
| `nirugestured daemon` on a desktop | 11.7 MB plus `libinput debug-events` 5.5 MB on every input device | 0.5 MB, no libinput |
| Binary | Python 3 script | 0.8 MB and 0.6 MB, static |

The end-to-end check is `tests/xvfb.sh TARGET_DIR` (history from real
clipboard owners, filters, INCR, `list`/`copy`/`clear`, fake touchpads,
swipes under NIRUWM, hotplug).

## Building from source

```sh
cargo build --release --locked
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

The shell tests in `tests/` are run by CI against the release build. Notes on
the window lifecycle and bar reliability work are in
[docs/window-lifecycle-fix.md](docs/window-lifecycle-fix.md) and
[docs/agent-window-lifecycle-oneshot.md](docs/agent-window-lifecycle-oneshot.md).

## Status, disclaimer and how it's made

**Status: beta.** NIRUWM runs my desktop every day on Debian, Arch and Void;
the core is stable for me, while newer pieces such as the Scroll layout and
automatic display switching still get regular fixes.

NIRUX and every niru* project are made by me, Nicklas Rudolfsson
([@nirucon](https://github.com/nirucon)), for me. They are tailored to my own
needs, preferences and workflows, on my own machines. If they fit yours too,
that's a nice bonus.

- **Free and open source.** Anyone is free to use, study, change and share
  it under the [MIT License](LICENSE).
- **No guarantees.** There is no warranty of any kind. Use it at your own
  risk, read what you install and keep backups of anything that matters.
- **How it's made.** Some of these projects I built from scratch by hand. In
  more recent releases I have used Claude, Anthropic's AI, to do much of the
  heavy lifting under my direction: I decide what to build and how it should
  behave, and I test it on my own machines. It saves me a lot of time, and
  the result is quite OK.
- **Alpha, beta, dev, and maybe forever.** Most things here are alpha, beta
  or dev, and may stay that way. Maybe one day there will be a real stable
  release, but given how fast development moves, and how I am as a person,
  maybe never :)

| Label | Meaning |
|---|---|
| dev | Under active construction; may not build, install or work yet. |
| alpha | Works on my machines, but incomplete or rough; expect breaking changes. |
| beta | In daily use on my machines and mostly complete; rough edges remain. |

## License

MIT License, see [LICENSE](LICENSE). Copyright (c) 2026 Nicklas Rudolfsson.
