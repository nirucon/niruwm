//! Configuration shared by NIRUWM and NIRUBAR.
//!
//! The file lives in `~/.config/niruwm/config.toml` (or `$XDG_CONFIG_HOME`).
//! Both programs read it; unknown keys are ignored so that installing NIRUBAR
//! before or after NIRUWM never rejects the other program's settings.
//!
//! The old 0.1 path `~/.config/niru/config.toml` is still read when the new
//! file does not exist, so an existing alpha configuration keeps working.
use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn parse_clock(s: &str) -> Option<(u32, u32)> {
    let (hour, minute) = s.trim().split_once(':')?;
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: String,
    pub gap: u16,
    /// A workspace showing one tiled window (or the monocle layout) draws it
    /// without gap and border (NIRUWM 0.32 made this a setting; it was
    /// always on before).
    pub smart_gaps: bool,
    pub border_width: u16,
    pub bar_height: u16,
    pub master_ratio: f32,
    pub terminal: Vec<String>,
    /// Optional second terminal (`Super+Shift+Enter`).
    pub terminal_alt: Vec<String>,
    pub browser: Vec<String>,
    pub launcher: Vec<String>,
    pub font_path: Option<String>,
    pub font_size: f32,
    pub bar: Bar,
    /// Optional bindings. When empty, the built-in table is used. Entries
    /// replace a default binding with the same keys.
    pub keys: Vec<crate::bindings::RawBinding>,
    pub wallpaper: WallpaperConfig,
    /// Optional applications to open on named workspaces after login.
    pub autostart: AutostartConfig,
    /// Launcher-invoked workspace recipes. Empty means no recipes.
    pub recipes: Vec<Recipe>,
    pub monitors: MonitorsConfig,
    pub scratchpad: ScratchpadConfig,
    /// Window swallowing: a program started from a terminal takes the
    /// terminal's place until it closes. On when the table is absent.
    pub swallow: SwallowConfig,
    /// Studio mode (`niructl studio`): what it pauses while recording, and
    /// whether a DAW window turns it on. Every key is optional.
    pub studio: StudioConfig,
    /// Window rules, applied when a window is first managed.
    pub rules: Vec<Rule>,
    /// Picture-in-picture (`[pip]`, NIRUWM 0.32): a small window that stays
    /// in a corner on every workspace of its screen.
    pub pip: PipConfig,
    /// Desktop modes (`[modes.NAME]` changes a built-in mode,
    /// `[[modes.custom]]` adds one; NIRUWM 0.47).
    pub modes: ModesConfig,
    /// The Scroll layout (`[scroll]`, NIRUWM 0.43).
    pub scroll: ScrollConfig,
    /// Reopen the last closed window (`[reopen]`, Super+Shift+T, NIRUWM
    /// 0.49). On when the table is absent.
    pub reopen: ReopenConfig,
    /// Manual night-light settings shared by `niructl` and the WM.
    pub nightlight: NightlightConfig,
    /// Screensaver and lock timing. Read by NIRUIDLE, accepted here so the
    /// shared configuration file validates as a whole.
    #[serde(default)]
    pub idle: IdleConfig,
    pub brightness: BrightnessConfig,
    /// Battery charge limit (`[battery]`, NIRUWM 0.25.2), set by `niructl battery`.
    pub battery: BatteryConfig,
    /// What NIRUX says on screen when it changes something by itself
    /// (`[notices]`).
    pub notices: NoticesConfig,
    /// Settings NIRUBAR reads from the same file. It refuses unknown fields as
    /// strictly as this program does, so every setting either program knows
    /// has to be accepted here, or the shared file is a config the other one
    /// refuses: 0.14.0 shipped a bar setting this program did not know, and
    /// the whole session failed to start. `{bar}` marks fields that belong to
    /// the bar alone; the window manager ignores them.
    pub weather_latitude: f64,
    pub weather_longitude: f64,
    /// Start the programs that were open when the last session ended.
    /// Read by NIRUWM only; NIRUBAR accepts it because the file is shared.
    pub restore_session: bool,
}

/// `[pip]`: Super+Alt+P makes the focused window small, floating and on every
/// workspace in a corner; browser picture-in-picture windows (YouTube's PiP
/// button) get the same treatment by themselves when `auto` is on.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct PipConfig {
    /// Width as a percentage of the screen width (10 to 60).
    pub size: u16,
    /// "bottom-right", "bottom-left", "top-right" or "top-left".
    pub corner: String,
    /// Browser picture-in-picture windows become PiP windows when they open.
    pub auto: bool,
}

impl Default for PipConfig {
    fn default() -> Self {
        Self {
            size: 25,
            corner: "bottom-right".into(),
            auto: true,
        }
    }
}

/// `[reopen]`: NIRUWM remembers the last closed windows (their command line,
/// working directory, screen and workspace, in memory only) so Super+Shift+T
/// (`reopen_closed`, `niructl reopen-closed`) starts the most recent one
/// again on its workspace (NIRUWM 0.49).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ReopenConfig {
    /// Off: nothing is remembered and the key does nothing.
    pub enabled: bool,
}

impl Default for ReopenConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// `[scroll]`: how the Scroll layout moves its view (NIRUWM 0.43).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ScrollConfig {
    /// How long the view takes to slide to the focused column, in
    /// milliseconds (0 to 1000; 0 jumps at once).
    pub animation_ms: u32,
    /// `never` (default): the view moves only as far as needed to show the
    /// focused column. `always`: the focused column is centred.
    pub center: String,
}

impl Default for ScrollConfig {
    fn default() -> Self {
        Self {
            animation_ms: 160,
            center: "never".into(),
        }
    }
}

/// `[notices]`: the notification NIRUX shows when it changes something by
/// itself (frugal mode, the automatic power profile, the night light's
/// evening and morning), with where to change it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct NoticesConfig {
    pub auto_changes: bool,
}

impl Default for NoticesConfig {
    fn default() -> Self {
        Self { auto_changes: true }
    }
}

pub const PIP_CORNERS: [&str; 4] = ["bottom-right", "bottom-left", "top-left", "top-right"];

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScratchpadConfig {
    /// Command that provides the default scratchpad window (Super+Shift+S).
    pub command: Vec<String>,
    /// Size as a share of the screen.
    pub width: f32,
    pub height: f32,
    /// Hide the shown scratchpad as soon as another window gets the focus
    /// (for example when the pointer moves onto a window outside it). Off by
    /// default: a shown scratchpad stays on top until its key hides it.
    pub hide_on_focus_loss: bool,
    /// Numbered scratchpads 1-9 (Super+Alt+1..9). A slot does not have to be
    /// listed: any window can be sent to any slot with Super+Alt+Shift+N.
    /// Listing one gives it a program to start on first use and/or its own size.
    #[serde(rename = "slot")]
    pub slots: Vec<ScratchpadSlot>,
}

/// One numbered scratchpad in `[[scratchpad.slot]]`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ScratchpadSlot {
    /// 1-9: the digit in Super+Alt+N.
    pub number: u8,
    /// Program started the first time the slot is opened. Empty means the
    /// slot only holds windows sent to it.
    pub command: Vec<String>,
    /// Size as a share of the screen; unset uses [scratchpad] width/height.
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// The class a scratchpad command gives its window: the value of `--class`,
/// `-class`, `--app-id`, `-name` or `--name`. Without one there is no way to
/// recognise the window, so the command cannot be a scratchpad.
pub fn scratchpad_class(command: &[String]) -> Option<String> {
    let mut args = command.iter().peekable();
    while let Some(arg) = args.next() {
        // `--class=name` is accepted as well as `--class name`.
        if let Some((flag, value)) = arg.split_once('=') {
            if is_class_flag(flag) && !value.is_empty() {
                return Some(value.to_string());
            }
        }
        if is_class_flag(arg) {
            if let Some(name) = args.peek().filter(|n| !n.is_empty()) {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn is_class_flag(arg: &str) -> bool {
    matches!(arg, "--class" | "-class" | "--app-id" | "-name" | "--name")
}

/// How well a window's `WM_CLASS` matches a scratchpad class: 2 when one part
/// of WM_CLASS is exactly that class (any case), 1 when it only contains it,
/// 0 otherwise. Exact matches win, so a `scratch-btop` slot is never taken by
/// the default `scratchpad` or the other way round.
pub fn class_match(class: &str, wm_class: &str) -> u8 {
    let needle = class.to_ascii_lowercase();
    if needle.is_empty() {
        return 0;
    }
    let lower = wm_class.to_ascii_lowercase();
    // alacritty accepts `instance,general` in one argument.
    let wanted: Vec<&str> = needle.split(',').filter(|n| !n.is_empty()).collect();
    let exact = lower
        .split(|ch: char| ch == '\0' || ch.is_whitespace())
        .filter(|part| !part.is_empty())
        .any(|part| wanted.contains(&part));
    if exact {
        2
    } else if lower.contains(&needle) {
        1
    } else {
        0
    }
}

impl ScratchpadConfig {
    /// True when a window with this `WM_CLASS` is the default scratchpad.
    ///
    /// Only the value of `--class` (or `-class`) counts. A command without one
    /// never matches, so ordinary windows of the same program stay tiled.
    pub fn matches_class(&self, wm_class: &str) -> bool {
        scratchpad_class(&self.command).is_some_and(|class| class_match(&class, wm_class) > 0)
    }

    /// The configured entry for slot `n` (1-9), if the file lists one.
    pub fn slot(&self, n: u8) -> Option<&ScratchpadSlot> {
        self.slots.iter().find(|s| s.number == n)
    }

    /// The command that starts slot `n`: the default command for 0, the
    /// slot's own for 1-9, or nothing for a slot without one.
    pub fn command_for(&self, n: u8) -> Option<&[String]> {
        if n == 0 {
            return Some(&self.command);
        }
        self.slot(n)
            .map(|s| s.command.as_slice())
            .filter(|c| !c.is_empty())
    }

    /// Width and height (shares of the screen) for slot `n`.
    pub fn size_for(&self, n: u8) -> (f32, f32) {
        match self.slot(n) {
            Some(s) if n != 0 => (
                s.width.unwrap_or(self.width),
                s.height.unwrap_or(self.height),
            ),
            _ => (self.width, self.height),
        }
    }

    /// The slot a newly mapped window belongs to, judged by its `WM_CLASS`:
    /// 0 for the default scratchpad, 1-9 for a numbered slot with a command,
    /// or None for an ordinary window. Exact class matches beat partial ones.
    pub fn slot_for_class(&self, wm_class: &str) -> Option<u8> {
        let mut best: Option<(u8, u8)> = None;
        let candidates = std::iter::once((0u8, self.command.as_slice())).chain(
            self.slots
                .iter()
                .filter(|s| !s.command.is_empty())
                .map(|s| (s.number, s.command.as_slice())),
        );
        for (n, command) in candidates {
            let Some(class) = scratchpad_class(command) else {
                continue;
            };
            let score = class_match(&class, wm_class);
            if score > 0 && best.map_or(true, |(_, b)| score > b) {
                best = Some((n, score));
            }
        }
        best.map(|(n, _)| n)
    }

    /// Every configured scratchpad command, for session files written by
    /// older versions that still name one.
    pub fn commands(&self) -> impl Iterator<Item = &[String]> {
        std::iter::once(self.command.as_slice()).chain(
            self.slots
                .iter()
                .filter(|s| !s.command.is_empty())
                .map(|s| s.command.as_slice()),
        )
    }

    /// Check the section; every message names the setting to fix.
    pub fn validate(&self) -> std::result::Result<(), String> {
        let size_ok = |v: f32| (0.1..=0.95).contains(&v);
        if !size_ok(self.width) || !size_ok(self.height) {
            return Err("scratchpad.width and height must be between 0.1 and 0.95".into());
        }
        if self.command.is_empty() {
            return Err("scratchpad.command must not be empty".into());
        }
        // A scratchpad without a class would either never appear or, worse,
        // capture every window of its program.
        if scratchpad_class(&self.command).is_none() {
            return Err(
                "scratchpad.command needs a window class, for example [\"kitty\", \"--class\", \"scratchpad\"]"
                    .into(),
            );
        }
        let mut seen = Vec::new();
        let mut classes = vec![scratchpad_class(&self.command)
            .unwrap_or_default()
            .to_ascii_lowercase()];
        for slot in &self.slots {
            let n = slot.number;
            if !(1..=9).contains(&n) {
                return Err(format!(
                    "scratchpad.slot number must be 1 to 9 (Super+Alt+1..9), got {n}"
                ));
            }
            if seen.contains(&n) {
                return Err(format!("scratchpad.slot {n} is listed twice"));
            }
            seen.push(n);
            for (name, value) in [("width", slot.width), ("height", slot.height)] {
                if value.is_some_and(|v| !size_ok(v)) {
                    return Err(format!(
                        "scratchpad.slot {n}: {name} must be between 0.1 and 0.95"
                    ));
                }
            }
            if slot.command.is_empty() {
                continue;
            }
            let Some(class) = scratchpad_class(&slot.command) else {
                return Err(format!(
                    "scratchpad.slot {n}: command needs a window class, for example [\"kitty\", \"--class\", \"scratch-{n}\", \"-e\", \"btop\"]"
                ));
            };
            let class = class.to_ascii_lowercase();
            if classes.contains(&class) {
                return Err(format!(
                    "scratchpad.slot {n}: class {class:?} is already used by another scratchpad; give each one its own --class"
                ));
            }
            classes.push(class);
        }
        Ok(())
    }
}

/// `[swallow]`: a window opened by a program that was started from a terminal
/// takes the terminal's place (workspace, tiling position, floating size)
/// and the terminal is hidden until that window closes, as in dwm's swallow
/// patch. Every key is optional: a file without the table has it on.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SwallowConfig {
    pub enabled: bool,
    /// Window classes (either part of WM_CLASS, any case) that are
    /// terminals. A listed value replaces the default list.
    pub terminals: Vec<String>,
    /// Window classes that never swallow a terminal. A listed value replaces
    /// the default list.
    pub exclude: Vec<String>,
}

/// Terminals NIRUX ships (NIRUTERM, kitty) and the common others.
pub const SWALLOW_TERMINALS: &[&str] = &[
    "niruterm",
    "kitty",
    "Alacritty",
    "st",
    "st-256color",
    "XTerm",
    "UXTerm",
    "foot",
    "footclient",
    "wezterm",
    "org.wezfurlong.wezterm",
    "URxvt",
    "urxvt",
    "ghostty",
    "com.mitchellh.ghostty",
    "konsole",
    "gnome-terminal",
    "gnome-terminal-server",
    "xfce4-terminal",
    "terminator",
    "tilix",
    "sakura",
    "lxterminal",
];

/// Windows that never swallow: event testers, the NIRU suite's own overlays,
/// and browsers, which hand the window to a running instance and leave the
/// terminal anyway.
pub const SWALLOW_EXCLUDE: &[&str] = &[
    "xev",
    "nirulauncher",
    "nirunotify",
    "nirulock",
    "niruscreensaver",
    "nirushot",
    "niruclip",
    "nirudictate",
    "niruio",
    "niru-agent",
    "firefox",
    "firefox-esr",
    "librewolf",
    "chromium",
    "chromium-browser",
    "google-chrome",
    "brave-browser",
    "brave",
    "helium",
    "vivaldi-stable",
    "zen",
];

impl Default for SwallowConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            terminals: Vec::new(),
            exclude: Vec::new(),
        }
    }
}

impl SwallowConfig {
    /// Whether a `WM_CLASS` value ("instance\0class\0") names a terminal.
    pub fn is_terminal(&self, class: &str) -> bool {
        class_listed(class, &self.terminals, SWALLOW_TERMINALS)
    }

    /// Whether a `WM_CLASS` value is on the never-swallow list.
    pub fn is_excluded(&self, class: &str) -> bool {
        class_listed(class, &self.exclude, SWALLOW_EXCLUDE)
    }
}

/// `[studio]`: studio (DAW) mode, `niructl studio on|off|toggle|status`.
/// While it is on it pauses the screen saver and idle lock for this session
/// only, turns on Do Not Disturb, stops the compositor, selects a power
/// profile (one for AC power, one for battery) and forces the PipeWire
/// buffer (quantum) and, if asked, the sample rate; turning it off puts back
/// what it changed. By default a DAW window turns it on and closing the last
/// one turns it off. Every key is optional.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct StudioConfig {
    /// Pause the screen saver, idle lock and display-off while it is on.
    pub idle: bool,
    /// Do Not Disturb (no notification popups or sounds).
    pub dnd: bool,
    /// Stop picom while it is on and start it again afterwards.
    pub compositor: bool,
    /// The power profile while it is on, on AC power or on a machine without
    /// a system battery; "" or "keep" leaves it alone.
    pub power_profile: String,
    /// The power profile while it is on and the laptop runs on battery;
    /// "" or "keep" (the default) leaves it alone.
    pub power_profile_battery: String,
    /// The PipeWire graph quantum (buffer size in frames) forced while it is
    /// on (`clock.force-quantum`); 0 leaves PipeWire alone. A power of two
    /// from 16 to 8192. Since 0.59 this is the RECORD buffer: the size
    /// studio mode starts with and `niructl studio buffer record` selects.
    pub pipewire_quantum: u32,
    /// 0.59: the PLAY (listen and mix) buffer, `niructl studio buffer
    /// play`; 0 (the default) is the same as `pipewire_quantum`.
    pub pipewire_quantum_play: u32,
    /// 0.59: a DAW that asks for its own buffer while studio mode is on
    /// (NIRUDAW, through `niructl studio buffer N --by NAME`) gets it;
    /// false keeps `pipewire_quantum` whatever the DAW asks.
    pub daw_buffer: bool,
    /// The PipeWire sample rate forced while it is on (`clock.force-rate`);
    /// 0 (the default) leaves it alone.
    pub pipewire_rate: u32,
    /// Turn studio mode on when a DAW window (`daw_classes`) appears, and
    /// off again when the last one closes if it was turned on that way.
    pub auto_enable: bool,
    /// Window classes (either part of WM_CLASS, any case) that are DAWs.
    pub daw_classes: Vec<String>,
    /// DAW windows and every window that belongs to them (plugin and FX
    /// windows, mixer, dialogs: their transients) are drawn fully opaque,
    /// and are marked `_NIRUWM_DAW` so NIRUX's picom.conf leaves out their
    /// shadow and fading. Stacked translucent plugin windows that redraw all
    /// the time flickered under picom. Applies whether studio mode is on or
    /// off; `false` leaves them to the compositor's settings.
    pub daw_opaque: bool,
    /// On battery with `power_profile_battery = "keep"`: one notification
    /// when studio mode turns on, asking for the charger (the AC profile is
    /// selected once it is plugged in, whatever this says).
    pub battery_notice: bool,
    /// While it is on, watch PipeWire for xruns (`pw-top -b`) and say when
    /// they repeat, with buffer advice.
    pub xrun_watch: bool,
    /// More than this many xruns within `xrun_window_seconds` show the
    /// bar's xrun warning (`_NIRUWM_XRUNS`).
    pub xrun_limit: u32,
    pub xrun_window_seconds: u32,
    /// Xruns in the first this many seconds after the watch starts (studio
    /// mode just switched PipeWire's quantum), and after a driver appears or
    /// changes its quantum or rate (a DAW opened its device with another
    /// buffer), are not counted: the switch itself drops a few blocks.
    pub xrun_grace_seconds: u32,
    /// 0.60: real-time shielding while it is on (`shield.rs`): desktop
    /// programs run at nice 10 and off the audio core, systemd's app and
    /// background slices at a low CPU weight; PipeWire, WirePlumber, JACK,
    /// NIRUDAW, REAPER (and any program with a real-time thread) keep
    /// their own. Everything is put back when studio mode turns off.
    pub shield: bool,
    /// 0.60: the CPUs kept free of desktop programs: "auto" (the audio
    /// thread's core with its SMT siblings, as NIRUDAW chooses it, on a
    /// machine with 4 cores or more), "off", or a list such as "0,6".
    pub shield_cpus: String,
    /// 0.60: more program names (the process name, any case, a `*` at
    /// either end matches anything) that shielding leaves alone.
    pub shield_exempt: Vec<String>,
    /// 0.60: the CPU at full speed while it is on (not on battery): the
    /// energy preference `performance`, or the `performance` governor
    /// where the CPU has no preference (`cpuperf.rs`). Put back exactly
    /// afterwards. Needs NIRUX's udev rule for the audio group.
    pub cpu_performance: bool,
    /// 0.61: the animated screensaver (NIRUSCREENSAVER) while studio mode
    /// or the real-time shield is on. False (the default): NIRUIDLE blanks
    /// the screen instead, a plain dark screen that costs the audio
    /// nothing (an animated screensaver raised DAW tails on studio, 2-5
    /// missed blocks at 128 frames), and stops one already running when
    /// studio mode turns on. The lock and display-off follow `[idle]` as
    /// usual when `idle = false`; with `idle = true` (the default) the
    /// whole ladder is paused anyway. True brings the old screensaver back.
    pub screensaver: bool,
}

/// 0.60: `[studio] shield_cpus`: `Ok(None)` for "auto", `Ok(Some(empty))`
/// for "off", else the listed CPUs ("0,6", "0-1").
pub fn shield_cpus(text: &str) -> std::result::Result<Option<Vec<usize>>, String> {
    let t = text.trim();
    match t.to_ascii_lowercase().as_str() {
        "" | "auto" => return Ok(None),
        "off" | "none" => return Ok(Some(Vec::new())),
        _ => {}
    }
    let mut cpus = Vec::new();
    for part in t.split(',') {
        let part = part.trim();
        let bad = || format!("\"{t}\" is not auto, off or a CPU list such as \"0,6\"");
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let a: usize = a.parse().map_err(|_| bad())?;
        let b: usize = b.parse().map_err(|_| bad())?;
        if a > b || b >= 1024 {
            return Err(bad());
        }
        cpus.extend(a..=b);
    }
    cpus.sort_unstable();
    cpus.dedup();
    Ok(Some(cpus))
}

/// The built-in desktop modes, in menu order (`desktop_mode.rs` has their
/// words and definitions).
pub const BUILTIN_MODES: &[&str] = &[
    "default", "meeting", "focus", "strict", "studio", "evening", "present", "game",
];

/// Other names for the default mode.
pub const DEFAULT_ALIASES: &[&str] = &["normal", "clear"];

/// What a desktop mode changes (`[modes.NAME]`, `[[modes.custom]]`). Every
/// key is optional: a key left out keeps this computer's own value (the
/// baseline, `~/.config/niruwm/mode-baseline.toml`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ModeDef {
    /// Custom modes only: the name for `niructl mode set NAME`.
    pub name: Option<String>,
    pub label: Option<String>,
    /// A Nirufont icon name (`mode-focus`, `eye-off` ...).
    pub icon: Option<String>,
    pub description: Option<String>,
    /// `off`, `on`, `meeting` or `hold`.
    pub dnd: Option<String>,
    /// `power-saver`, `balanced` or `performance`.
    pub power_profile: Option<String>,
    /// Every screen at this percent.
    pub brightness: Option<u32>,
    /// Every screen this many points from its baseline.
    pub brightness_delta: Option<i32>,
    /// `off`, `on` or a colour temperature in Kelvin.
    pub night_light: Option<NightLightSetting>,
    pub volume: Option<u32>,
    pub volume_delta: Option<i32>,
    /// `unmute` or `mute`.
    pub mic: Option<String>,
    pub mic_level: Option<u32>,
    /// `full`, `quiet` or `strict`.
    pub bar: Option<String>,
    /// Studio mode with it (`niructl studio`).
    pub studio: Option<bool>,
    /// Keep the screen awake.
    pub idle_inhibit: Option<bool>,
    /// The default time limit in minutes; 0 for none.
    pub minutes: Option<u32>,
}

/// `night_light = "off" | "on" | 2700`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum NightLightSetting {
    Kelvin(u32),
    Word(String),
}

impl ModeDef {
    /// This definition with the keys `over` sets replacing its own. An
    /// absolute brightness or volume replaces a delta and the other way
    /// round.
    pub fn merged(&self, over: &ModeDef) -> ModeDef {
        let mut m = self.clone();
        macro_rules! take {
            ($($f:ident),*) => {$(
                if over.$f.is_some() {
                    m.$f = over.$f.clone();
                }
            )*};
        }
        take!(
            name,
            label,
            icon,
            description,
            dnd,
            power_profile,
            night_light,
            mic,
            mic_level,
            bar,
            studio,
            idle_inhibit,
            minutes
        );
        if over.brightness.is_some() || over.brightness_delta.is_some() {
            m.brightness = over.brightness;
            m.brightness_delta = over.brightness_delta;
        }
        if over.volume.is_some() || over.volume_delta.is_some() {
            m.volume = over.volume;
            m.volume_delta = over.volume_delta;
        }
        m
    }

    /// The values a mode cannot use, in words.
    pub fn validate(&self, what: &str) -> std::result::Result<(), String> {
        let one_of = |key: &str, v: &Option<String>, allowed: &[&str]| match v {
            Some(v) if !allowed.contains(&v.as_str()) => Err(format!(
                "{what}.{key} must be {}, not {v:?}",
                allowed.join(", ")
            )),
            _ => Ok(()),
        };
        one_of("dnd", &self.dnd, &["off", "on", "meeting", "hold"])?;
        one_of(
            "power_profile",
            &self.power_profile,
            &["power-saver", "balanced", "performance"],
        )?;
        one_of("mic", &self.mic, &["unmute", "mute"])?;
        one_of("bar", &self.bar, &["full", "quiet", "strict"])?;
        let percent = |key: &str, v: Option<u32>| match v {
            Some(v) if v > 100 => Err(format!("{what}.{key} must be 0 to 100")),
            _ => Ok(()),
        };
        percent("brightness", self.brightness)?;
        percent("volume", self.volume)?;
        percent("mic_level", self.mic_level)?;
        let delta = |key: &str, v: Option<i32>| match v {
            Some(v) if !(-100..=100).contains(&v) => {
                Err(format!("{what}.{key} must be -100 to 100"))
            }
            _ => Ok(()),
        };
        delta("brightness_delta", self.brightness_delta)?;
        delta("volume_delta", self.volume_delta)?;
        if self.brightness.is_some() && self.brightness_delta.is_some() {
            return Err(format!("{what}: brightness or brightness_delta, not both"));
        }
        if self.volume.is_some() && self.volume_delta.is_some() {
            return Err(format!("{what}: volume or volume_delta, not both"));
        }
        match &self.night_light {
            Some(NightLightSetting::Kelvin(k)) if !(1000..=10000).contains(k) => {
                return Err(format!("{what}.night_light must be 1000 to 10000 K"));
            }
            Some(NightLightSetting::Word(w)) if !matches!(w.as_str(), "on" | "off") => {
                return Err(format!(
                    "{what}.night_light must be off, on or a temperature in Kelvin"
                ));
            }
            _ => {}
        }
        if self.minutes.is_some_and(|m| m > 1440) {
            return Err(format!("{what}.minutes must be 0 to 1440"));
        }
        if let Some(icon) = &self.icon {
            if nirufont_icons::by_name(icon).is_none() {
                return Err(format!("{what}.icon {icon:?} is not a Nirufont icon name"));
            }
        }
        if let Some(label) = &self.label {
            if label.trim().is_empty() || label.chars().count() > 40 {
                return Err(format!("{what}.label must be 1 to 40 characters"));
            }
        }
        Ok(())
    }
}

/// Whether NAME can name a custom mode: 1 to 24 of a-z, 0-9 and `-`.
pub fn valid_mode_name(name: &str) -> bool {
    (1..=24).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
}

/// `[modes]`: `[modes.focus]` and the others change a built-in mode,
/// `[[modes.custom]]` adds a mode.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(try_from = "toml::Value")]
pub struct ModesConfig {
    pub builtin: std::collections::BTreeMap<String, ModeDef>,
    pub custom: Vec<ModeDef>,
    /// `[modes.auto_meeting]`: meeting mode while a call app uses the
    /// microphone or a camera.
    pub auto_meeting: AutoMeetingConfig,
}

/// Apps that count as a call when they capture the microphone or a camera
/// (`[modes.auto_meeting] apps`): browsers (web apps such as Teams, Meet
/// and Jitsi run in them) and call programs. Each entry matches a whole
/// word of the app's name or program, in any case.
pub const AUTO_MEETING_APPS: &[&str] = &[
    "helium",
    "chromium",
    "chrome",
    "firefox",
    "librewolf",
    "brave",
    "vivaldi",
    "msedge",
    "microsoft edge",
    "opera",
    "epiphany",
    "teams",
    "zoom",
    "discord",
    "vesktop",
    "webcord",
    "slack",
    "skype",
    "signal",
    "jitsi",
    "webex",
    "whatsapp",
    "telegram",
    "telegramdesktop",
    "element",
    "mumble",
    "teamspeak",
    "ts3client",
    "linphone",
    "zoiper",
];

/// Never a call, even when an entry of `apps` matches too
/// (`[modes.auto_meeting] ignore`): DAWs, plugin hosts, recorders, Wine
/// (Windows DAWs) and JACK clients. Recording music is not a meeting.
pub const AUTO_MEETING_IGNORE: &[&str] = &[
    "reaper",
    "ardour",
    "bitwig",
    "bitwig studio",
    "audacity",
    "nirudamb",
    "nirudictate",
    "carla",
    "qtractor",
    "renoise",
    "lmms",
    "zrythm",
    "ml-studio",
    "musescore",
    "hydrogen",
    "guitarix",
    "jack",
    "jackd",
    "pw jack",
    "wine",
    "wine64",
    "wine preloader",
    "wine64 preloader",
    "yabridge",
    "obs",
    "obs studio",
];

/// `[modes.auto_meeting]`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AutoMeetingConfig {
    /// On by default.
    pub enabled: bool,
    /// Call apps; the list replaces the built-in one.
    pub apps: Vec<String>,
    /// Never calls; the list replaces the built-in one.
    pub ignore: Vec<String>,
    /// A call must last this long before meeting mode comes (a test of the
    /// microphone in a browser does not count).
    pub start_seconds: u32,
    /// The call must have ended this long before the mode before it comes
    /// back (rejoining or a dropped connection keeps the meeting).
    pub end_seconds: u32,
}

impl Default for AutoMeetingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            apps: AUTO_MEETING_APPS.iter().map(|a| (*a).into()).collect(),
            ignore: AUTO_MEETING_IGNORE.iter().map(|a| (*a).into()).collect(),
            start_seconds: 8,
            end_seconds: 45,
        }
    }
}

impl AutoMeetingConfig {
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.start_seconds > 600 {
            return Err("modes.auto_meeting.start_seconds is 0 to 600".into());
        }
        if !(1..=3600).contains(&self.end_seconds) {
            return Err("modes.auto_meeting.end_seconds is 1 to 3600".into());
        }
        for (what, list) in [("apps", &self.apps), ("ignore", &self.ignore)] {
            if list.iter().any(|a| a.trim().is_empty() || a.len() > 64) {
                return Err(format!(
                    "modes.auto_meeting.{what}: every entry is 1 to 64 characters"
                ));
            }
        }
        Ok(())
    }
}

impl TryFrom<toml::Value> for ModesConfig {
    type Error = String;
    fn try_from(v: toml::Value) -> std::result::Result<Self, String> {
        let toml::Value::Table(t) = v else {
            return Err("[modes] must be a table".into());
        };
        let mut out = ModesConfig::default();
        for (key, value) in t {
            if key == "custom" {
                out.custom = value.try_into().map_err(|e| format!("modes.custom: {e}"))?;
            } else if key == "auto_meeting" {
                out.auto_meeting = value
                    .try_into()
                    .map_err(|e| format!("modes.auto_meeting: {e}"))?;
            } else {
                let def: ModeDef = value.try_into().map_err(|e| format!("modes.{key}: {e}"))?;
                out.builtin.insert(key, def);
            }
        }
        Ok(out)
    }
}

impl ModesConfig {
    pub fn validate(&self) -> std::result::Result<(), String> {
        self.auto_meeting.validate()?;
        for (name, def) in &self.builtin {
            if !BUILTIN_MODES.contains(&name.as_str()) {
                return Err(format!(
                    "[modes.{name}]: no such built-in mode (they are {}); a new mode is a [[modes.custom]] entry",
                    BUILTIN_MODES.join(", ")
                ));
            }
            if def.name.is_some() {
                return Err(format!("[modes.{name}]: a built-in mode keeps its name"));
            }
            def.validate(&format!("modes.{name}"))?;
        }
        let mut seen = std::collections::HashSet::new();
        for def in &self.custom {
            let name = def
                .name
                .as_deref()
                .ok_or("every [[modes.custom]] needs a name")?;
            if !valid_mode_name(name) {
                return Err(format!(
                    "modes.custom name {name:?}: use 1 to 24 of a-z, 0-9 and -"
                ));
            }
            if BUILTIN_MODES.contains(&name) || DEFAULT_ALIASES.contains(&name) {
                return Err(format!(
                    "modes.custom name {name:?} is a built-in mode; change it with [modes.{name}]"
                ));
            }
            if !seen.insert(name) {
                return Err(format!("modes.custom names {name:?} twice"));
            }
            def.validate(&format!("modes.custom.{name}"))?;
        }
        Ok(())
    }
}

/// The sample rates `[studio] pipewire_rate` accepts (0 keeps the rate).
pub const STUDIO_RATES: &[u32] = &[44100, 48000, 88200, 96000, 176400, 192000];

/// Window classes that are DAWs (or plugin hosts) when `[studio]
/// daw_classes` is not set: each matches either part of WM_CLASS, in any
/// case. Only programs whose own windows are DAW windows: a match makes the
/// window opaque and without shadow, and with `auto_enable` turns studio
/// mode on.
pub const DAW_CLASSES: &[&str] = &[
    "REAPER",
    "Bitwig Studio",
    "Ardour",
    "Carla",
    "Qtractor",
    "Renoise",
    "LMMS",
    "Zrythm",
    "nirudaw",
    "ml-studio",
];

impl Default for StudioConfig {
    fn default() -> Self {
        Self {
            idle: true,
            dnd: true,
            compositor: true,
            power_profile: "performance".into(),
            power_profile_battery: "keep".into(),
            pipewire_quantum: 256,
            pipewire_quantum_play: 0,
            daw_buffer: true,
            pipewire_rate: 0,
            auto_enable: true,
            daw_classes: DAW_CLASSES.iter().map(|c| (*c).into()).collect(),
            daw_opaque: true,
            battery_notice: true,
            xrun_watch: true,
            xrun_limit: 3,
            xrun_window_seconds: 30,
            xrun_grace_seconds: 10,
            shield: true,
            shield_cpus: "auto".into(),
            shield_exempt: Vec::new(),
            cpu_performance: true,
            screensaver: false,
        }
    }
}

impl StudioConfig {
    /// 0.59: the RECORD buffer (`pipewire_quantum`; None: studio mode
    /// leaves PipeWire's buffer alone).
    pub fn record_quantum(&self) -> Option<u32> {
        (self.pipewire_quantum != 0).then_some(self.pipewire_quantum)
    }

    /// 0.59: the PLAY buffer (`pipewire_quantum_play`, else the record
    /// buffer).
    pub fn play_quantum(&self) -> Option<u32> {
        let r = self.record_quantum()?;
        Some(if self.pipewire_quantum_play != 0 {
            self.pipewire_quantum_play
        } else {
            r
        })
    }

    /// The profile to select on AC power, or `None` to leave it alone.
    pub fn power_profile(&self) -> Option<&str> {
        let p = self.power_profile.trim();
        (!p.is_empty() && p != "keep").then_some(p)
    }

    /// The profile to select for a power source ("ac", "battery" or
    /// "unknown", which counts as AC), or `None` to leave it alone.
    #[allow(dead_code)] // niructl reads it; the WM shares this file
    pub fn power_profile_for(&self, source: &str) -> Option<&str> {
        if source == "battery" {
            let p = self.power_profile_battery.trim();
            (!p.is_empty() && p != "keep").then_some(p)
        } else {
            self.power_profile()
        }
    }

    /// The `[studio]` values the WM and niructl cannot use.
    pub fn validate(&self) -> std::result::Result<(), String> {
        let q = self.pipewire_quantum;
        if q != 0 && (!q.is_power_of_two() || !(16..=8192).contains(&q)) {
            return Err(format!(
                "studio.pipewire_quantum must be 0 (keep) or a power of two from 16 to 8192, not {q}"
            ));
        }
        let q = self.pipewire_quantum_play;
        if q != 0 && (!q.is_power_of_two() || !(16..=8192).contains(&q)) {
            return Err(format!(
                "studio.pipewire_quantum_play must be 0 (same as pipewire_quantum) or a power of two from 16 to 8192, not {q}"
            ));
        }
        if self.xrun_limit > 1000 {
            return Err(format!(
                "studio.xrun_limit must be 0 to 1000, not {}",
                self.xrun_limit
            ));
        }
        if !(5..=600).contains(&self.xrun_window_seconds) {
            return Err(format!(
                "studio.xrun_window_seconds must be 5 to 600, not {}",
                self.xrun_window_seconds
            ));
        }
        if self.xrun_grace_seconds > 120 {
            return Err(format!(
                "studio.xrun_grace_seconds must be 0 to 120, not {}",
                self.xrun_grace_seconds
            ));
        }
        shield_cpus(&self.shield_cpus).map_err(|e| format!("studio.shield_cpus: {e}"))?;
        if let Some(bad) = self
            .shield_exempt
            .iter()
            .find(|n| n.trim().trim_matches('*').is_empty())
        {
            return Err(format!(
                "studio.shield_exempt: {bad:?} is not a program name"
            ));
        }
        if self.pipewire_rate != 0 && !STUDIO_RATES.contains(&self.pipewire_rate) {
            return Err(format!(
                "studio.pipewire_rate must be 0 (keep) or one of 44100, 48000, 88200, 96000, 176400, 192000, not {}",
                self.pipewire_rate
            ));
        }
        Ok(())
    }

    /// Whether a `WM_CLASS` value ("instance\0class\0") is a DAW window.
    #[allow(dead_code)] // the WM reads it; niructl shares this file
    pub fn is_daw(&self, class: &str) -> bool {
        !self.daw_classes.is_empty() && class_listed(class, &self.daw_classes, &[])
    }
}

/// Either part of `class` equals (ignoring case) an entry of `configured`, or
/// of `defaults` when nothing is configured.
fn class_listed(class: &str, configured: &[String], defaults: &[&str]) -> bool {
    let parts: Vec<&str> = class.split('\0').filter(|p| !p.is_empty()).collect();
    let hit = |name: &str| parts.iter().any(|p| p.eq_ignore_ascii_case(name.trim()));
    if configured.is_empty() {
        defaults.iter().any(|name| hit(name))
    } else {
        configured.iter().any(|name| hit(name))
    }
}

impl Default for ScratchpadConfig {
    fn default() -> Self {
        Self {
            command: vec!["kitty".into(), "--class".into(), "scratchpad".into()],
            width: 0.6,
            height: 0.6,
            hide_on_focus_loss: false,
            slots: Vec::new(),
        }
    }
}

/// One window rule.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Substring matched against the window class or instance name.
    pub class: String,
    /// Workspace index (0-based) to open on. Omitted means "current".
    #[allow(dead_code)] // read by niruwm, not by niructl
    pub workspace: Option<u32>,
    /// Open floating instead of tiled.
    #[allow(dead_code)]
    pub floating: Option<bool>,
    /// Center a floating window on its monitor when it first maps.
    #[allow(dead_code)]
    pub center: Option<bool>,
    /// Keep this floating window visible on every workspace of its monitor.
    #[allow(dead_code)]
    pub sticky: Option<bool>,
    /// Optional compositor opacity, 1-100 percent.
    #[allow(dead_code)]
    pub opacity: Option<u8>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NightlightConfig {
    /// Degrees, north positive. 0,0 means "not configured" for solar use.
    pub latitude: f64,
    /// Degrees, east positive.
    pub longitude: f64,
    /// Kelvin applied when night light is enabled.
    pub temperature: u32,
    /// `gradual` (the default), `solar`, `fixed` or `manual`.
    pub mode: String,
    /// Fixed schedule start, local time `HH:MM`.
    pub on: String,
    /// Fixed schedule end, local time `HH:MM`.
    pub off: String,
    /// Neutral daytime temperature for solar and gradual mode.
    pub day_temperature: u32,
    /// Gradual mode: Kelvin at the evening start, from where the screen
    /// glides to `temperature`.
    pub start_temperature: u32,
    /// Gradual mode: the evening never starts before this local time
    /// (`HH:MM`), even when the sun sets earlier.
    pub not_before: String,
    /// Gradual mode: local time (`HH:MM`) the night temperature is reached,
    /// at least one hour after the start.
    pub deepest_at: String,
}

/// Screensaver and lock timing, stored in `[idle]`.
///
/// NIRUIDLE owns the timers; NIRUWM only accepts the section so the shared
/// file stays valid. The names in the file are `screensaver_timeout` and
/// `lock_after_screensaver`; the older `*_minutes` spellings are accepted as
/// aliases so an existing file keeps working.
///
/// The three timers have a second set for a laptop on battery
/// (`*_battery`, NIRUWM 0.48): by default the lock and the display-off
/// come after two minutes instead of five. A machine without a battery
/// always uses the first set. An unset battery key is the shorter of its
/// default and the AC value, so a shorter (or zero) AC value the owner
/// chose is never made longer on battery.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdleConfig {
    /// Minutes of inactivity before the screensaver starts.
    #[serde(alias = "screensaver_timeout_minutes", alias = "idle_minutes")]
    pub screensaver_timeout: u32,
    /// Minutes the screensaver stays up before the session locks. 0 locks at
    /// `screensaver_timeout`, in place of the screensaver.
    #[serde(alias = "lock_after_screensaver_minutes", alias = "lock_after_minutes")]
    pub lock_after_screensaver: u32,
    /// Minutes after locking (or after the last input at the lock screen)
    /// before the display is switched off. 0 keeps it on.
    #[serde(alias = "dpms_off_minutes")]
    pub dpms_off_after_lock: u32,
    /// `screensaver_timeout` on battery (default 15).
    pub screensaver_timeout_battery: Option<u32>,
    /// `lock_after_screensaver` on battery (default 2).
    pub lock_after_screensaver_battery: Option<u32>,
    /// `dpms_off_after_lock` on battery (default 2).
    pub dpms_off_after_lock_battery: Option<u32>,
    /// Lock when the lid is closed while other screens keep the machine
    /// awake (docked). Undocked, logind suspends and the session locks first.
    pub lock_on_lid_close: bool,
    /// Let programs (browsers playing video, calls, mpv, VLC) pause the
    /// screensaver, lock and display-off through `org.freedesktop.ScreenSaver`
    /// on the session bus. `false` ignores their requests.
    pub honor_app_inhibit: bool,
    /// Bluetooth address of a phone (`AA:BB:CC:DD:EE:FF`) whose absence locks
    /// the session. Empty (the default) turns the proximity lock off.
    pub proximity_device: String,
    /// Seconds the phone must be out of reach before the session locks.
    pub proximity_lock_after: u32,
    /// What NIRUWM does when the display comes back from DPMS off or the
    /// machine from sleep: look whether every screen really woke and re-set
    /// a screen that did not, once (NIRUWM 0.54). `true`/`"on"` (default),
    /// `false`/`"off"`, or `"mst"` to also re-set every DisplayPort MST
    /// screen (a dock or hub, names like `DP-1-1`) once after each wake.
    /// Lives in `[idle]` beside `dpms_off_after_lock`; NIRUBAR does not
    /// check the keys of this section, so it accepts the new one.
    #[allow(dead_code)] // read by niruwm, not by niructl
    pub display_wake_check: WakeCheck,
}

impl Default for IdleConfig {
    fn default() -> Self {
        Self {
            screensaver_timeout: 15,
            lock_after_screensaver: 5,
            dpms_off_after_lock: 5,
            screensaver_timeout_battery: None,
            lock_after_screensaver_battery: None,
            dpms_off_after_lock_battery: None,
            lock_on_lid_close: true,
            honor_app_inhibit: true,
            proximity_device: String::new(),
            proximity_lock_after: 30,
            display_wake_check: WakeCheck::On,
        }
    }
}

/// Whether `text` is a Bluetooth address in the `AA:BB:CC:DD:EE:FF` form.
pub fn is_bluetooth_address(text: &str) -> bool {
    let parts: Vec<&str> = text.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

impl IdleConfig {
    /// Accepted range for `proximity_lock_after`, in seconds. Shorter than
    /// ten seconds would lock on one missed answer; longer than ten minutes
    /// is what the ordinary idle lock is for.
    pub const PROXIMITY_SECONDS: std::ops::RangeInclusive<u32> = 10..=600;

    /// Largest accepted value. A day is already an unreachable idle screen;
    /// anything longer is a typo, and a wrapped or huge timer would leave the
    /// session either unlocked forever or locked immediately.
    pub const MAX_MINUTES: u32 = 24 * 60;

    /// The defaults on battery: screensaver, lock after it, display off
    /// after the lock, in minutes.
    pub const BATTERY_DEFAULTS: [u32; 3] = [15, 2, 2];

    /// The timers on AC power: screensaver, lock after it, display off
    /// after the lock, in minutes.
    pub fn ac_minutes(&self) -> [u32; 3] {
        [
            self.screensaver_timeout,
            self.lock_after_screensaver,
            self.dpms_off_after_lock,
        ]
    }

    /// The timers on battery. A key that is not set is the shorter of its
    /// default and the AC value.
    pub fn battery_minutes(&self) -> [u32; 3] {
        let ac = self.ac_minutes();
        let set = [
            self.screensaver_timeout_battery,
            self.lock_after_screensaver_battery,
            self.dpms_off_after_lock_battery,
        ];
        std::array::from_fn(|i| set[i].unwrap_or(Self::BATTERY_DEFAULTS[i].min(ac[i])))
    }

    /// Read `[idle]` from the shared config file, clamped to safe values.
    /// Returns `None` when the file is absent, unreadable or has no section,
    /// so a broken file never changes the timers.
    #[allow(dead_code)] // called by niruidle; the other binaries accept the section
    pub fn defaults_from_shared_file() -> Option<Self> {
        let text = std::fs::read_to_string(directory().join("config.toml")).ok()?;
        let value: toml::Value = text.parse().ok()?;
        let idle = value.get("idle")?;
        let parsed: Self = idle.clone().try_into().ok()?;
        Some(parsed.safe())
    }

    /// The configured values with out-of-range entries replaced by defaults,
    /// so one bad number cannot leave the screen unlocked indefinitely.
    #[allow(dead_code)] // used by niruidle
    pub fn safe(&self) -> Self {
        Self {
            screensaver_timeout: clamp_minutes(self.screensaver_timeout, 15),
            lock_after_screensaver: self.lock_after_screensaver.min(Self::MAX_MINUTES),
            dpms_off_after_lock: self.dpms_off_after_lock.min(Self::MAX_MINUTES),
            screensaver_timeout_battery: self
                .screensaver_timeout_battery
                .map(|m| clamp_minutes(m, Self::BATTERY_DEFAULTS[0])),
            lock_after_screensaver_battery: self
                .lock_after_screensaver_battery
                .map(|m| m.min(Self::MAX_MINUTES)),
            dpms_off_after_lock_battery: self
                .dpms_off_after_lock_battery
                .map(|m| m.min(Self::MAX_MINUTES)),
            lock_on_lid_close: self.lock_on_lid_close,
            honor_app_inhibit: self.honor_app_inhibit,
            proximity_device: if is_bluetooth_address(self.proximity_device.trim()) {
                self.proximity_device.trim().to_ascii_uppercase()
            } else {
                String::new()
            },
            proximity_lock_after: self.proximity_lock_after.clamp(
                *Self::PROXIMITY_SECONDS.start(),
                *Self::PROXIMITY_SECONDS.end(),
            ),
            display_wake_check: self.display_wake_check,
        }
    }

    /// Validate after parsing. Only the screensaver timeout must be positive:
    /// a zero would mean "never", which is the one value that silently leaves
    /// a machine unlocked.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.screensaver_timeout == 0 {
            return Err("idle.screensaver_timeout must be at least 1 minute".into());
        }
        if self.screensaver_timeout > Self::MAX_MINUTES {
            return Err(format!(
                "idle.screensaver_timeout must be at most {} minutes",
                Self::MAX_MINUTES
            ));
        }
        if self.lock_after_screensaver > Self::MAX_MINUTES {
            return Err(format!(
                "idle.lock_after_screensaver must be at most {} minutes",
                Self::MAX_MINUTES
            ));
        }
        if let Some(m) = self.screensaver_timeout_battery {
            if !(1..=Self::MAX_MINUTES).contains(&m) {
                return Err(format!(
                    "idle.screensaver_timeout_battery must be between 1 and {} minutes",
                    Self::MAX_MINUTES
                ));
            }
        }
        for (name, value) in [
            ("dpms_off_after_lock", Some(self.dpms_off_after_lock)),
            (
                "lock_after_screensaver_battery",
                self.lock_after_screensaver_battery,
            ),
            (
                "dpms_off_after_lock_battery",
                self.dpms_off_after_lock_battery,
            ),
        ] {
            if value.is_some_and(|m| m > Self::MAX_MINUTES) {
                return Err(format!(
                    "idle.{name} must be at most {} minutes",
                    Self::MAX_MINUTES
                ));
            }
        }
        let device = self.proximity_device.trim();
        if !device.is_empty() && !is_bluetooth_address(device) {
            return Err(format!(
                "idle.proximity_device must be a Bluetooth address like AA:BB:CC:DD:EE:FF, not {device:?}"
            ));
        }
        if !Self::PROXIMITY_SECONDS.contains(&self.proximity_lock_after) {
            return Err(format!(
                "idle.proximity_lock_after must be between {} and {} seconds",
                Self::PROXIMITY_SECONDS.start(),
                Self::PROXIMITY_SECONDS.end()
            ));
        }
        Ok(())
    }
}

#[allow(dead_code)] // used by niruidle's safe()
fn clamp_minutes(value: u32, fallback: u32) -> u32 {
    if (1..=IdleConfig::MAX_MINUTES).contains(&value) {
        value
    } else {
        fallback
    }
}

impl Default for NightlightConfig {
    fn default() -> Self {
        Self {
            latitude: 0.0,
            longitude: 0.0,
            temperature: 3500,
            mode: "gradual".into(),
            on: "20:00".into(),
            off: "07:00".into(),
            day_temperature: 6500,
            start_temperature: 5500,
            not_before: "19:00".into(),
            deepest_at: "22:00".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrightnessConfig {
    /// brightnessctl device name or wildcard. Empty uses the default.
    pub device: String,
    /// Percentage step for `niructl brightness up/down`.
    pub step: u32,
    /// 0.45.0: below the backlight's own floor (0 to 9 % on the perceptual
    /// scale) dim the picture in software through the X gamma, together with
    /// the night light. The lowest step stays clearly visible.
    pub dim_below_floor: bool,
}

impl Default for BrightnessConfig {
    fn default() -> Self {
        Self {
            device: String::new(),
            step: 5,
            dim_below_floor: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BatteryConfig {
    /// Stop charging at this percentage (50..=100; 100 means no limit).
    pub charge_limit: u32,
    /// The power profile follows the power source (NIRUWM 0.26): one profile
    /// on battery, another on AC. Studio mode wins while it is on.
    pub auto_profile: bool,
    /// The profile on battery; "" or "keep" leaves it alone. When it is
    /// `power-saver`, `power_saver_below_percent` decides when it starts.
    pub profile_on_battery: String,
    /// NIRUWM 0.53: with `profile_on_battery = "power-saver"` the laptop
    /// stays on `balanced` on battery while the charge is at or above this
    /// percentage, and turns to `power-saver` only below it. It goes back
    /// to `balanced` at this value plus 5 (or on AC). 0 never uses
    /// power-saver on battery; 100 uses it for the whole battery (the
    /// behaviour before 0.53). On some laptops power-saver caps the CPU
    /// clock hard (2 GHz on AMD Strix Point), which makes the desktop lag.
    pub power_saver_below_percent: u32,
    /// The profile on AC; "" or "keep" leaves it alone.
    pub profile_on_ac: String,
    /// With NIRUSLEEP on (`nirux hibernate on`): minutes of sleep before the
    /// machine saves to disk and switches off; 0 keeps plain suspend.
    pub hibernate_after_minutes: u32,
    /// Frugal mode on battery (NIRUWM 0.40): no title scroll in the bar, a
    /// still screensaver and lock scene, and the compositor off; on AC all
    /// of it returns. `niructl session` switches it with the power source.
    pub frugal: bool,
    /// Whether frugal mode stops the compositor (NIRUWM 0.44). false keeps
    /// picom (transparency, shadows) on battery while frugal mode does the
    /// rest.
    pub frugal_compositor: bool,
}

impl Default for BatteryConfig {
    fn default() -> Self {
        Self {
            charge_limit: 80,
            auto_profile: true,
            profile_on_battery: "power-saver".into(),
            profile_on_ac: "balanced".into(),
            power_saver_below_percent: 30,
            hibernate_after_minutes: 120,
            frugal: true,
            frugal_compositor: true,
        }
    }
}

/// The profile names power-profiles-daemon knows.
pub const POWER_PROFILES: [&str; 3] = ["performance", "balanced", "power-saver"];

/// Points above `power_saver_below_percent` the charge must reach before a
/// low battery counts as recovered, so the profile does not flap.
pub const POWER_SAVER_HYSTERESIS: u32 = 5;

impl BatteryConfig {
    /// Whether the battery counts as low (power-saver territory) at
    /// `percent`, given whether it counted as low at the last look. Below
    /// `power_saver_below_percent` it becomes low; it stays low until the
    /// charge reaches the threshold plus [`POWER_SAVER_HYSTERESIS`]. A
    /// battery that does not report its charge counts as low, as every
    /// battery did before 0.53 (unless the threshold is 0).
    pub fn battery_low(&self, percent: Option<u32>, was_low: Option<bool>) -> bool {
        let t = self.power_saver_below_percent.min(100);
        if t == 100 {
            return true;
        }
        match (percent, was_low) {
            (None, _) => t > 0,
            (Some(p), Some(true)) => p < t + POWER_SAVER_HYSTERESIS,
            (Some(p), _) => p < t,
        }
    }

    /// The profile for a power source ("ac" or "battery"), or `None` to
    /// leave the profile alone (auto off, "keep", "" or an unknown source).
    /// `low_battery` (see [`Self::battery_low`]): on battery a
    /// `profile_on_battery` of power-saver only applies when the battery is
    /// low; above that the profile is balanced.
    #[allow(dead_code)] // niructl reads it; the WM shares this file
    pub fn profile_for(&self, source: &str, low_battery: bool) -> Option<&str> {
        if !self.auto_profile {
            return None;
        }
        let p = match source {
            "ac" => self.profile_on_ac.trim(),
            "battery" => self.profile_on_battery.trim(),
            _ => return None,
        };
        if source == "battery" && p == "power-saver" && !low_battery {
            return Some("balanced");
        }
        (!p.is_empty() && p != "keep").then_some(p)
    }
}

/// Every layout name a workspace can start with.
pub const VALID_LAYOUTS: [&str; 13] = [
    "tile",
    "left",
    "bstack",
    "bstack-horizontal",
    "monocle",
    "deck",
    "centered",
    "centeredfloat",
    "grid",
    "gaplessgrid",
    "floating",
    "fibonacci",
    "scroll",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MonitorsConfig {
    /// Workspaces per screen when a screen has no profile below.
    pub workspaces: usize,
    /// Per-screen overrides, matched by RandR output name.
    pub profiles: Vec<MonitorProfile>,
    /// Which layout each workspace starts with, in workspace order. An empty
    /// entry keeps the default (tile). The list may be shorter than the
    /// workspace count; those workspaces stay tiled.
    #[serde(default)]
    pub layouts: Vec<String>,
    /// Master ratios per workspace, written by NIRUWM.
    #[serde(default)]
    pub master_ratios: Vec<f32>,
    /// Master counts per workspace, written by NIRUWM.
    #[serde(default)]
    pub nmasters: Vec<usize>,
    /// The key of the workspace already shown goes back to the workspace
    /// used before it (i3's `workspace_auto_back_and_forth`). Off by
    /// default (NIRUWM 0.41).
    #[serde(default)]
    pub back_and_forth: bool,
}

/// `[idle] display_wake_check`: the look at the screens after a DPMS wake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WakeCheck {
    /// No check, no log line, nothing re-set.
    Off,
    /// Check and log every wake; re-set a screen only when the check says it
    /// did not wake (RandR `link-status` Bad, or the kernel connector off,
    /// disconnected or without EDID while X shows it).
    #[default]
    On,
    /// As `On`, and also re-set each DisplayPort MST screen once after every
    /// wake, for a dock whose screen stays black although all looks fine.
    Mst,
}

impl<'de> Deserialize<'de> for WakeCheck {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = WakeCheck;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("true, false, \"on\", \"off\" or \"mst\"")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<WakeCheck, E> {
                Ok(if v { WakeCheck::On } else { WakeCheck::Off })
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<WakeCheck, E> {
                match v.trim().to_ascii_lowercase().as_str() {
                    "on" | "true" | "yes" => Ok(WakeCheck::On),
                    "off" | "false" | "no" => Ok(WakeCheck::Off),
                    "mst" => Ok(WakeCheck::Mst),
                    _ => Err(E::invalid_value(serde::de::Unexpected::Str(v), &self)),
                }
            }
        }
        d.deserialize_any(Visitor)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonitorProfile {
    /// RandR output name, for example `eDP-1` or `HDMI-1`.
    pub name: String,
    /// Workspace labels this screen shows instead of 1..10.
    pub workspaces: Vec<String>,
    /// When true, this screen receives focus at login and opens new windows
    /// when the pointer is outside every screen.
    #[allow(dead_code)] // read by niruwm, not by niructl
    pub primary: bool,
    /// This screen's workspace layouts, in workspace order. Overrides the
    /// common `monitors.layouts` for the workspaces it lists.
    #[serde(default)]
    pub layouts: Vec<String>,
    /// Master ratios per workspace, written by NIRUWM.
    #[serde(default)]
    pub master_ratios: Vec<f32>,
    /// Master counts per workspace, written by NIRUWM.
    #[serde(default)]
    pub nmasters: Vec<usize>,
}

impl Default for MonitorsConfig {
    fn default() -> Self {
        Self {
            workspaces: 10,
            profiles: Vec::new(),
            layouts: Vec::new(),
            master_ratios: Vec::new(),
            nmasters: Vec::new(),
            back_and_forth: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WallpaperConfig {
    /// NIRUWM sets and rotates the wallpaper only when this is true.
    /// Leave it false when another program should keep managing it.
    pub enabled: bool,
    /// Directory to pick pictures from.
    pub dir: String,
    /// `random` (new picture each rotation), `fixed` (one picture, kept),
    /// or `single` (always `file`).
    pub mode: String,
    /// Used by `mode = "single"`.
    pub file: String,
    /// Minutes between changes. 0 disables rotation.
    pub rotation_minutes: u32,
    /// How the picture fills the screen: `fill` (crop), `fit` (letterbox),
    /// `stretch` or `center` (no scaling).
    pub scale: String,
    /// A specific list of files to rotate through. Empty means every image in
    /// `dir`. Paths may use ~.
    pub files: Vec<String>,
    /// Pick a new picture every time the session starts, even in `fixed` mode.
    pub shuffle_on_start: bool,
    /// When the theme changes, use that theme's wallpaper from `theme_dir`.
    /// Custom `single` wallpapers are never overridden.
    pub follow_theme: bool,
    /// Directory holding NIRUX-installed theme wallpapers. A custom theme
    /// `foo` may provide `nirux-wallpaper-foo-4k.png` or `-8k.png`.
    pub theme_dir: String,
    /// Which picture a theme shows: `art` (each theme's own artwork) or
    /// `signature` (the NIRUX Signature picture in the theme's colours,
    /// `nirux-wallpaper-signature-foo-4k.png`), falling back to the artwork
    /// when a theme has no Signature picture.
    pub theme_style: String,
    /// Pictures for one named screen. A screen without an entry inherits the
    /// common settings above. Entries survive a screen being unplugged.
    pub outputs: Vec<OutputWallpaper>,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            dir: "~/Pictures/Wallpapers".into(),
            mode: "random".into(),
            file: String::new(),
            rotation_minutes: 10,
            scale: "smart".into(),
            files: Vec::new(),
            shuffle_on_start: true,
            follow_theme: true,
            theme_dir: "~/Pictures/Wallpapers/NIRU".into(),
            theme_style: "art".into(),
            outputs: Vec::new(),
        }
    }
}

/// One screen's own picture, overriding the common wallpaper settings.
///
/// The screen is named by its RandR output (`eDP-1`, `DP-2`), never by its
/// position in a list, so a cable moved to another port is a different screen
/// and keeps the old entry for when it returns to the original port.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutputWallpaper {
    /// RandR output name, matched exactly.
    pub output: String,
    /// `inherit` (the default), `theme` (always this theme's own picture),
    /// or `single` (this file, and only this file).
    pub mode: String,
    /// Image used by `mode = "single"`; empty means "pick from `dir`".
    pub file: String,
    /// `fill`, `fit`, `stretch` or `center`; empty inherits the common scale.
    pub scale: String,
}

impl Default for OutputWallpaper {
    fn default() -> Self {
        Self {
            output: String::new(),
            mode: "inherit".into(),
            file: String::new(),
            scale: String::new(),
        }
    }
}

impl OutputWallpaper {
    /// True when this entry changes nothing and may be removed.
    pub fn is_inherit(&self) -> bool {
        self.mode != "theme" && self.file.trim().is_empty()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutostartConfig {
    /// Run the entries at login. Empty `apps` means nothing starts.
    pub enabled: bool,
    /// Seconds to wait after each workspace group before switching to the next.
    pub settle_seconds: u32,
    /// How long to wait for a launched program's window before moving on.
    pub window_timeout_ms: u64,
    /// Workspace to return to when the sequence finishes. 0 leaves the last one.
    pub return_workspace: u32,
    /// Milliseconds to wait after a terminal (niruterm, kitty, ...) opened
    /// before the next app starts. Also used by `[[recipes]]`.
    #[allow(dead_code)] // read by niructl, not by the WM binary
    pub wait_terminal_ms: u64,
    /// The same after a browser or web app (Helium, Chromium, NIRUWEBAPP).
    #[allow(dead_code)]
    pub wait_browser_ms: u64,
    /// The same after a chat app (Discord and its clients).
    #[allow(dead_code)]
    pub wait_chat_ms: u64,
    /// The same after any other app.
    #[allow(dead_code)]
    pub wait_other_ms: u64,
    /// Applications to start, grouped by 1-based workspace.
    pub apps: Vec<AutostartApp>,
}

/// The longest wait after one app, in milliseconds (`wait_*_ms`,
/// `wait_after_ms`).
pub const AUTOSTART_WAIT_MAX_MS: u64 = 30_000;

impl Default for AutostartConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            settle_seconds: 2,
            window_timeout_ms: 5000,
            return_workspace: 1,
            wait_terminal_ms: 1000,
            wait_browser_ms: 2000,
            wait_chat_ms: 3000,
            wait_other_ms: 0,
            apps: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutostartApp {
    /// 1-based workspace number.
    pub workspace: u32,
    /// Optional substring matched against WM_CLASS instance/class. Without it,
    /// autostart keeps the legacy fixed spacing and does not wait for a window.
    #[allow(dead_code)] // read by niructl, not by the WM binary
    #[serde(default)]
    pub class: Option<String>,
    /// Argument list, never passed through a shell.
    pub command: Vec<String>,
    /// Milliseconds to wait after this app opened before the next one
    /// starts, instead of the `[autostart] wait_*_ms` default for its kind.
    #[allow(dead_code)] // read by niructl, not by the WM binary
    #[serde(default)]
    pub wait_after_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    #[serde(default)]
    pub apps: Vec<AutostartApp>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bar {
    /// `true` renders the bar as a dock window (NIRUWM only). Ignored by
    /// standalone use.
    pub enabled: bool,
    /// Screen edge: `top` (default) or `bottom`. NIRUWM tells NIRUBAR which
    /// edge to use; an unknown value behaves as `top`.
    pub position: String,
    /// Show a short hint of the focused window's title between the tags and
    /// the clock. `false` keeps the bar minimal: tags and clock only.
    /// Written as `title` in older configs; `show_title` is preferred.
    #[serde(alias = "title")]
    pub show_title: bool,
    /// Maximum number of characters kept from the window title.
    pub title_max: usize,
    /// Width reserved per workspace cell, in pixels.
    pub cell_width: u16,
    /// Separator drawn between the status groups.
    pub separator: String,
    /// Modules to show, in order: workspaces, network, battery, clock.
    pub modules: Vec<String>,
    /// `true` (default) lets `nirux update` replace `modules` with the
    /// shipped default list; `false` keeps the user's own list. Read by
    /// nirux; accepted here so the shared file loads.
    #[allow(dead_code)]
    pub follow_default_modules: bool,
    /// Percent used (1-99) at which the bar's `disk` module appears. Read by
    /// NIRUBAR.
    pub disk_warn: u8,
    /// Bar modules hidden while presenting (`niructl present on`). Read by
    /// NIRUBAR 0.27; accepted here so the shared file loads.
    #[allow(dead_code)]
    pub presenting_hide: Vec<String>,
    /// Bar modules hidden in a desktop mode with `bar = "quiet"` (focus).
    /// Read by NIRUBAR 0.44; accepted here so the shared file loads.
    #[allow(dead_code)]
    pub quiet_hide: Vec<String>,
    /// `[bar.contextual]`: modules shown only when relevant (headset,
    /// drives, recording, dictation, media). Read by NIRUBAR.
    #[allow(dead_code)]
    pub contextual: Option<toml::Value>,
    /// `[bar.history]`: the bar's sampler (enabled, keep_hours). Read by
    /// NIRUBAR.
    #[allow(dead_code)]
    pub history: Option<toml::Value>,
    /// `[bar.workspaces]`: which workspaces the bar shows and their style
    /// (show, style, animate, icons, words). Read by NIRUBAR 0.45; accepted
    /// here so the shared file loads.
    #[allow(dead_code)]
    pub workspaces: Option<toml::Value>,
    /// `[bar.powerhog]`: when the bar's `powerhog` module shows a program
    /// that costs too much power on battery (enabled, cpu_percent, wakeups,
    /// sustain_seconds, interval_seconds, ignore). Read by NIRUBAR 0.46;
    /// accepted here so the shared file loads.
    #[allow(dead_code)]
    pub powerhog: Option<toml::Value>,
    /// Visibility of the optional microphone module. Read by NIRUBAR.
    pub microphone_visibility: String,
    /// When the bar shows the desktop mode icon: `always` (default) or
    /// `active` (hidden while the mode is normal). Read by NIRUBAR; an
    /// unknown value is reported and read as `always`.
    pub mode_visibility: String,
    /// The layout module's icon: `classic` (default) or `per-layout`. Read
    /// by NIRUBAR; accepted here so the shared file loads.
    #[allow(dead_code)]
    pub layout_icon: String,
    /// Workspace labels shown instead of 1..10.
    #[serde(default = "default_tags")]
    #[allow(dead_code)] // read by nirubar; accepted here so the shared file loads
    pub tags: Vec<String>,
    /// Preset for the workspace labels: 1 = numbers, 2 = icons, 3 = text.
    /// When set, it selects the labels and `tags` is ignored; an absent or
    /// unknown value keeps `tags`, which defaults to numbers.
    #[serde(default)]
    #[allow(dead_code)] // read by nirubar
    pub workspace_layout: Option<u32>,
    /// Show the date, the time, or both.
    pub show_date: bool,
    pub show_time: bool,
    pub date_format: String,
    pub time_format: String,
    /// Open a detail panel when a module is clicked.
    pub popups: bool,
    /// Characters kept from the media title.
    pub media_width: usize,
    /// Minutes between package update checks.
    pub update_check_minutes: u32,
    /// Let the bar own a system tray.
    pub tray: bool,
    /// Seconds before an open panel closes itself. 0 keeps it until dismissed.
    pub popup_timeout_seconds: u32,
    /// Battery segment in the bar. Read by NIRUBAR; declared here so the
    /// window manager accepts the shared file.
    pub battery: bool,
    /// Network icon in the bar. Read by NIRUBAR.
    pub network: bool,
    /// A separate `wifi` module after `network` when an adapter exists
    /// (NIRUSETTINGS' "Separate Wi-Fi segment"). Read by NIRUBAR.
    pub wifi: bool,
    /// Icons in the bar (Nirufont, else the old Font Awesome / Nerd Font
    /// glyphs, else words). Read by NIRUBAR.
    pub icons: bool,
    /// Seconds before the focused window's title is shown. Read by NIRUBAR.
    pub title_delay_seconds: u32,
    /// Width of the `pulse` graph in the bar's panel. Read by NIRUBAR.
    pub graph_width: usize,
    /// Draw the bar see-through through the compositor. Read by NIRUBAR.
    pub transparent: bool,
    /// Bar opacity in percent when `transparent` is true. Read by NIRUBAR.
    pub opacity: u32,
    /// Bar settings a newer NIRUBAR could add. Accepted, so updating one
    /// program never stops the other from starting.
    #[serde(flatten)]
    #[allow(dead_code)] // deliberately unread; accepting it is the point
    pub extra: std::collections::HashMap<String, toml::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "niru-noir".into(),
            gap: 8,
            smart_gaps: true,
            border_width: 2,
            bar_height: 28,
            master_ratio: 0.55,
            terminal: vec!["kitty".into()],
            terminal_alt: Vec::new(),
            browser: vec!["brave".into()],
            launcher: vec!["nirulauncher".into(), "--apps".into()],
            font_path: None,
            font_size: 15.0,
            bar: Bar::default(),
            keys: Vec::new(),
            wallpaper: WallpaperConfig::default(),
            autostart: AutostartConfig::default(),
            recipes: Vec::new(),
            monitors: MonitorsConfig::default(),
            nightlight: NightlightConfig::default(),
            idle: IdleConfig::default(),
            brightness: BrightnessConfig::default(),
            battery: BatteryConfig::default(),
            notices: NoticesConfig::default(),
            scratchpad: ScratchpadConfig::default(),
            swallow: SwallowConfig::default(),
            studio: StudioConfig::default(),
            rules: Vec::new(),
            pip: PipConfig::default(),
            modes: ModesConfig::default(),
            scroll: ScrollConfig::default(),
            reopen: ReopenConfig::default(),
            weather_latitude: 0.0,
            weather_longitude: 0.0,
            restore_session: false,
        }
    }
}

/// The default workspace labels: workspace 1 shows "1", and so on.
fn default_tags() -> Vec<String> {
    (1..=10).map(|n| n.to_string()).collect()
}

/// Workspace label presets, selected by `[bar] workspace_layout`.
///
/// Only the presentation changes; the workspace count and the Super+1..0
/// shortcuts are the same in every preset. The icon preset keeps its Font
/// Awesome glyphs here (the shared data); NIRUBAR draws each as its Nirufont
/// icon (ws-web, ws-code ...) and keeps the old glyph without Nirufont.
#[allow(dead_code)] // the table lives in nirubar; accepted here for validation
pub const WORKSPACE_LAYOUTS: u32 = 3;

/// Labels for a preset. `1` is numbers, `2` icons, `3` text.
#[allow(dead_code)]
pub fn workspace_layout_tags(layout: u32) -> Vec<String> {
    match layout {
        2 => [
            "\u{f0ac}", // globe: web
            "\u{f121}", // code: agent
            "\u{f086}", // comments: agent
            "\u{e795}", // terminal
            "\u{f075}", // comment: chat
            "\u{f0e0}", // envelope: mail
            "\u{f07b}", // folder
            "\u{f086}", // comments: chat
            "\u{f0e0}", // envelope: mail
            "\u{f07b}", // folder
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        3 => [
            "web", "ai", "ai", "ai", "term", "chat", "mail", "folder", "pchat", "term",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        _ => default_tags(),
    }
}

impl Bar {
    /// Labels to render. `workspace_layout` wins when it names a known preset;
    /// otherwise the explicit `tags` list is used, which defaults to numbers.
    #[allow(dead_code)] // read by nirubar
    pub fn effective_tags(&self) -> Vec<String> {
        match self.workspace_layout {
            Some(n) if (1..=WORKSPACE_LAYOUTS).contains(&n) => workspace_layout_tags(n),
            _ => self.tags.clone(),
        }
    }
}

/// NIRUBAR's default `[bar] presenting_hide`: the modules that could show
/// private status on a shared screen.
pub fn default_presenting_hide() -> Vec<String> {
    [
        "media",
        "notifications",
        "agent",
        "share",
        "tailscale",
        "updates",
        "niruxupdate",
        "restart",
        "nirusec",
        "dictation",
        "tasks",
        "weather",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            enabled: true,
            position: "top".into(),
            show_title: true,
            title_max: 20,
            cell_width: 30,
            separator: "|".into(),
            modules: vec![
                "workspaces".into(),
                "tabs".into(),
                "dictation".into(),
                "privacy".into(),
                "recording".into(),
                "scratchpad".into(),
                "layout".into(),
                "media".into(),
                "volume".into(),
                "microphone".into(),
                "headset".into(),
                "brightness".into(),
                "display".into(),
                "remote".into(),
                "tailscale".into(),
                "network".into(),
                "wifi".into(),
                "bluetooth".into(),
                "mode".into(),
                "dnd".into(),
                "awake".into(),
                "xruns".into(),
                "buffer".into(),
                "powerhog".into(),
                "battery".into(),
                "updates".into(),
                "niruxupdate".into(),
                "restart".into(),
                "nirusec".into(),
                "vault".into(),
                "timer".into(),
                "disk".into(),
                "drives".into(),
                "share".into(),
                "weather".into(),
                "clock".into(),
            ],
            follow_default_modules: true,
            disk_warn: 90,
            presenting_hide: default_presenting_hide(),
            quiet_hide: Vec::new(),
            contextual: None,
            history: None,
            workspaces: None,
            powerhog: None,
            tags: default_tags(),
            workspace_layout: None,
            microphone_visibility: "always".into(),
            mode_visibility: "always".into(),
            layout_icon: "classic".into(),
            show_date: true,
            show_time: true,
            date_format: "%Y-%m-%d".into(),
            time_format: "%H:%M".into(),
            popups: true,
            media_width: 32,
            update_check_minutes: 30,
            tray: true,
            popup_timeout_seconds: 6,
            battery: true,
            network: true,
            wifi: true,
            icons: true,
            title_delay_seconds: 0,
            graph_width: 24,
            transparent: true,
            opacity: 94,
            extra: std::collections::HashMap::new(),
        }
    }
}

/// The directory that holds `config.toml` and `themes/`.
pub fn directory() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("niruwm")
}

/// The copy of the last `config.toml` that loaded, used when the file has an
/// error. NIRUBAR reads the same copy.
pub fn last_good_path() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        })
        .join("niruwm")
        .join("config.last-good.toml")
}

/// Where every working version of `config.toml` is kept, newest last by
/// name: `YYYYMMDD-HHMMSS.toml`. `niructl config history`, `undo` and
/// `restore` read it; NIRUBAR writes its backups here too.
pub fn history_dir() -> PathBuf {
    last_good_path()
        .parent()
        .map(|p| p.join("config-history"))
        .unwrap_or_else(|| PathBuf::from("config-history"))
}

/// How many versions `history_record` keeps.
pub const HISTORY_KEEP: usize = 30;

/// The kept versions, newest first.
pub fn history_entries() -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(history_dir())
        .map(|dir| {
            dir.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries.reverse();
    entries
}

/// Keep `text` as a version unless an identical one is already kept, so
/// undoing to an older version does not push it to the top again and a
/// second undo goes one step further back. The oldest versions beyond
/// `HISTORY_KEEP` are removed. Returns the new file, if one was written.
pub fn history_record(text: &str) -> Option<PathBuf> {
    let entries = history_entries();
    if entries
        .iter()
        .any(|p| fs::read_to_string(p).ok().as_deref() == Some(text))
    {
        return None;
    }
    let dir = history_dir();
    fs::create_dir_all(&dir).ok()?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    // A sequence number keeps versions from the same second in order when
    // the names are sorted.
    let mut n = 0;
    let mut path = dir.join(format!("{stamp}-{n:02}.toml"));
    while path.exists() {
        n += 1;
        path = dir.join(format!("{stamp}-{n:02}.toml"));
    }
    let tmp = dir.join(format!(".{}.tmp", std::process::id()));
    fs::write(&tmp, text).ok()?;
    fs::rename(&tmp, &path).ok()?;
    let mut all = history_entries();
    while all.len() > HISTORY_KEEP {
        if let Some(old) = all.pop() {
            let _ = fs::remove_file(old);
        }
    }
    Some(path)
}

/// A parse error in a few words: "config.toml line 213: expected `.`, `=`".
pub fn short_error(e: &str) -> String {
    let mut line_no = None;
    let mut detail = None;
    for l in e.lines() {
        let t = l.trim();
        if let Some(rest) = t.strip_prefix("TOML parse error at line ") {
            line_no = rest.split(',').next().map(str::to_string);
        } else if !t.is_empty()
            && !t.starts_with('|')
            && !t
                .chars()
                .all(|c| c.is_ascii_digit() || c == ' ' || c == '|' || c == '^')
        {
            detail = Some(t.to_string());
        }
    }
    match (line_no, detail) {
        (Some(n), Some(d)) => format!("config.toml line {n}: {d}"),
        (Some(n), None) => format!("config.toml line {n}: syntax error"),
        _ => format!("config.toml: {}", e.lines().next().unwrap_or(e)),
    }
}

fn legacy_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("niru")
        .join("config.toml")
}

impl Config {
    pub fn load() -> Result<Self> {
        let primary = directory().join("config.toml");
        let text = match fs::read_to_string(primary) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match fs::read_to_string(legacy_path()) {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        let value = toml::Value::Table(Default::default());
                        let mut c: Self = value.clone().try_into()?;
                        apply_appearance_defaults(&mut c, &value);
                        c.normalize();
                        c.validate()?;
                        return Ok(c);
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) => return Err(e.into()),
        };
        let c = Self::from_text(&text)?;
        let value: toml::Value = text.parse()?;
        // A missing section silently selects the built-in default. For
        // `[wallpaper]` that default is "disabled", which stops the theme
        // wallpaper from ever being set. Say so instead of doing nothing.
        if value.get("wallpaper").is_none() {
            eprintln!(
                "niruwm: no [wallpaper] section in {}; wallpapers are disabled. \
                 Add it with `niructl theme <name>` or `nirux repair-wallpaper`.",
                directory().join("config.toml").display()
            );
        }
        Ok(c)
    }

    /// Parse and check the text of a `config.toml`.
    pub fn from_text(text: &str) -> Result<Self> {
        let value: toml::Value = text.parse()?;
        let mut c: Self = value.clone().try_into()?;
        apply_appearance_defaults(&mut c, &value);
        c.normalize();
        c.validate()?;
        Ok(c)
    }

    /// Values that are read leniently: a wrong one is reported and replaced
    /// by its default instead of failing the session.
    pub fn normalize(&mut self) {
        if !matches!(self.bar.mode_visibility.as_str(), "always" | "active") {
            eprintln!(
                "niruwm: bar.mode_visibility {:?} is not always or active; using always",
                self.bar.mode_visibility
            );
            self.bar.mode_visibility = "always".into();
        }
    }

    /// The configuration for starting a session, which a typing error must
    /// never end. A file that does not parse or check gives the last working
    /// copy (kept in the state directory each time the file loads), or the
    /// built-in defaults when there is none. The second value says what was
    /// wrong, for a notification.
    #[allow(dead_code)] // used by the WM binary, shared with niructl
    pub fn load_resilient() -> (Self, Option<String>) {
        match Self::load() {
            Ok(c) => {
                if let Ok(text) = fs::read_to_string(directory().join("config.toml")) {
                    let path = last_good_path();
                    if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
                        if let Some(dir) = path.parent() {
                            let _ = fs::create_dir_all(dir);
                        }
                        let tmp = path.with_extension("toml.tmp");
                        if fs::write(&tmp, &text).is_ok() {
                            let _ = fs::rename(&tmp, &path);
                        }
                    }
                    history_record(&text);
                }
                (c, None)
            }
            Err(e) => {
                let problem = short_error(&e.to_string());
                let fallback = fs::read_to_string(last_good_path())
                    .ok()
                    .and_then(|text| Self::from_text(&text).ok());
                let used = if fallback.is_some() {
                    "the last working settings"
                } else {
                    "the default settings"
                };
                eprintln!("niruwm: config.toml has an error, using {used}: {e}");
                let c = fallback.unwrap_or_else(|| {
                    let value = toml::Value::Table(Default::default());
                    let mut c: Self = value.clone().try_into().unwrap_or_default();
                    apply_appearance_defaults(&mut c, &value);
                    c
                });
                (
                    c,
                    Some(format!("{problem}\nUsing {used} until the file is fixed.")),
                )
            }
        }
    }

    /// Final binding table: the defaults with any user entry replacing the
    /// binding that uses the same keys.
    #[allow(dead_code)] // used by the WM binary, shared with niructl
    pub fn effective_keys(&self) -> Vec<crate::bindings::RawBinding> {
        use crate::bindings::{parse_sequence, RawBinding};
        // Overrides replace keys, not every other shortcut for the same action.
        // Use action="unbind" to explicitly release an unwanted default key.
        let mut table = crate::bindings::Action::defaults();
        // The defaults stay the front of the table; user entries are pushed
        // after them.
        let mut defaults = table.len();
        // The monitor KVM keys (kvm.toml) come before the user's own keys,
        // so a [[keys]] entry on the same keys still wins.
        let kvm_keys = crate::kvm::configured_bindings();
        for user in kvm_keys.iter().chain(self.keys.iter()) {
            let theirs = parse_sequence(&user.keys).ok();
            let mut index = 0;
            // A key belongs to one mode: `h` in the resize mode is not `h`.
            // The same keys replace any earlier entry (the last one wins). A
            // default also gives way when it would shadow the user's key: a
            // default single key on the first key of the user's chord (the
            // chord would not be used), or a default chord that starts with
            // the user's single key.
            table.retain(|b| {
                let is_default = index < defaults;
                index += 1;
                let keep = b.mode_name() != user.mode_name()
                    || !(b.keys.eq_ignore_ascii_case(&user.keys)
                        || match (parse_sequence(&b.keys), theirs.as_ref()) {
                            (Ok(ours), Some(theirs)) => {
                                ours == *theirs
                                    || (is_default
                                        && ours[0] == theirs[0]
                                        && (ours.len() == 1 || theirs.len() == 1))
                            }
                            _ => false,
                        });
                if !keep && is_default {
                    defaults -= 1;
                }
                keep
            });
            table.push(RawBinding {
                keys: user.keys.clone(),
                action: user.action.clone(),
                description: user.description.clone(),
                mode: user.mode.clone(),
            });
        }
        table
    }

    /// Settings that are valid but probably not meant. A window rule counts
    /// workspaces from 0 while autostart and recipes count from 1, so a rule
    /// written as `workspace = 8` for a program that autostart or a recipe
    /// puts on workspace 8 sends its later windows (a reply, a second window)
    /// to workspace 9.
    #[allow(dead_code)] // read by `niruwm --check-config`, not by niructl
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        let starts = self.autostart.apps.iter().map(|a| ("autostart", a)).chain(
            self.recipes
                .iter()
                .flat_map(|r| r.apps.iter().map(|a| ("recipe", a))),
        );
        let mut seen = std::collections::HashSet::new();
        for (from, app) in starts {
            let Some(class) = app.class.as_deref().filter(|c| !c.is_empty()) else {
                continue;
            };
            for rule in &self.rules {
                let Some(index) = rule.workspace else {
                    continue;
                };
                if rule.class.is_empty() || !class.contains(rule.class.as_str()) {
                    continue;
                }
                if index == app.workspace && seen.insert(&rule.class) {
                    out.push(format!(
                        "the rule for \"{}\" has workspace = {index}, which is workspace {} (rules count from 0), \
                         but {from} starts it on workspace {}; write workspace = {} in the rule",
                        rule.class,
                        index + 1,
                        app.workspace,
                        app.workspace.saturating_sub(1)
                    ));
                }
            }
        }
        out
    }

    #[allow(dead_code)] // niructl validates a candidate before writing it
    pub fn validate(&self) -> Result<()> {
        use std::fmt::Write as _;

        self.idle
            .validate()
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

        if !(8.0..=40.0).contains(&self.font_size)
            || !(0.1..=0.9).contains(&self.master_ratio)
            || self.gap > 100
            || self.border_width > 20
            || !(18..=100).contains(&self.bar_height)
            || self.terminal.is_empty()
            || self.launcher.is_empty()
        {
            return Err("Invalid geometry or empty command".into());
        }
        self.modes
            .validate()
            .map_err(|e| -> Box<dyn std::error::Error> { format!("modes: {e}").into() })?;
        if self.scroll.animation_ms > 1000 {
            return Err("scroll.animation_ms must be 0 to 1000".into());
        }
        if !matches!(self.scroll.center.as_str(), "never" | "always") {
            return Err("scroll.center must be never or always".into());
        }
        if !(10..=60).contains(&self.pip.size) {
            return Err("pip.size must be 10..60 (percent of the screen width)".into());
        }
        if !PIP_CORNERS.contains(&self.pip.corner.as_str()) {
            return Err(
                "pip.corner must be bottom-right, bottom-left, top-right or top-left".into(),
            );
        }
        if self.bar.cell_width < 12 || self.bar.cell_width > 200 {
            return Err("bar.cell_width must be between 12 and 200".into());
        }
        if !matches!(self.bar.microphone_visibility.as_str(), "always" | "muted") {
            return Err("bar.microphone_visibility must be always or muted".into());
        }
        if self.bar.title_max > 512 {
            return Err("bar.title_max must be at most 512".into());
        }
        if self.bar.media_width > 200 {
            return Err("bar.media_width must be at most 200".into());
        }
        if !["random", "fixed", "single"].contains(&self.wallpaper.mode.as_str()) {
            return Err("wallpaper.mode must be random, fixed or single".into());
        }
        let mut outputs = std::collections::HashSet::new();
        for o in &self.wallpaper.outputs {
            if o.output.trim().is_empty()
                || !o
                    .output
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err("wallpaper.outputs entries need a RandR output name".into());
            }
            if !outputs.insert(o.output.as_str()) {
                return Err(format!("wallpaper.outputs names {} twice", o.output).into());
            }
            if !["inherit", "theme", "single"].contains(&o.mode.as_str()) {
                return Err(format!(
                    "wallpaper.outputs {} mode must be inherit, theme or single",
                    o.output
                )
                .into());
            }
            if !o.scale.is_empty()
                && !["smart", "fill", "fit", "stretch", "center"].contains(&o.scale.as_str())
            {
                return Err(format!(
                    "wallpaper.outputs {} scale must be empty, smart, fill, fit, stretch or center",
                    o.output
                )
                .into());
            }
        }
        if self.monitors.workspaces == 0 || self.monitors.workspaces > 32 {
            return Err("monitors.workspaces must be between 1 and 32".into());
        }
        for p in &self.monitors.profiles {
            if p.name.is_empty() {
                return Err("monitors.profiles entries need a name".into());
            }
            // An incomplete profile with no workspace list is treated as a
            // per-output layout/primary override with the common workspace
            // count. A stale or interrupted layout save must not prevent the
            // whole graphical session from starting.
        }
        if let Some(bad) = self
            .monitors
            .layouts
            .iter()
            .find(|l| !VALID_LAYOUTS.contains(&l.as_str()))
        {
            return Err(format!("monitors.layouts: unknown layout {bad}").into());
        }
        for p in &self.monitors.profiles {
            if let Some(bad) = p
                .layouts
                .iter()
                .find(|l| !VALID_LAYOUTS.contains(&l.as_str()))
            {
                return Err(format!("monitors.profiles {}: unknown layout {bad}", p.name).into());
            }
        }
        if self
            .monitors
            .master_ratios
            .iter()
            .any(|r| !(0.1..=0.9).contains(r))
        {
            return Err("monitors.master_ratios entries must be between 0.1 and 0.9".into());
        }
        if self.monitors.nmasters.iter().any(|n| !(1..=32).contains(n)) {
            return Err("monitors.nmasters entries must be between 1 and 32".into());
        }
        for p in &self.monitors.profiles {
            if p.master_ratios.iter().any(|r| !(0.1..=0.9).contains(r)) {
                return Err(format!(
                    "monitors.profiles {}: master_ratios entries must be between 0.1 and 0.9",
                    p.name
                )
                .into());
            }
            if p.nmasters.iter().any(|n| !(1..=32).contains(n)) {
                return Err(format!(
                    "monitors.profiles {}: nmasters entries must be between 1 and 32",
                    p.name
                )
                .into());
            }
        }
        if !(-90.0..=90.0).contains(&self.nightlight.latitude)
            || !(-180.0..=180.0).contains(&self.nightlight.longitude)
            || !(1000..=10000).contains(&self.nightlight.temperature)
            || !(1000..=10000).contains(&self.nightlight.day_temperature)
            || !(1000..=10000).contains(&self.nightlight.start_temperature)
        {
            return Err("nightlight latitude/longitude/temperature out of range".into());
        }
        if !(50..=100).contains(&self.battery.charge_limit) {
            return Err("battery.charge_limit must be 50..100 (100 means no limit)".into());
        }
        if self.battery.power_saver_below_percent > 100 {
            return Err("battery.power_saver_below_percent must be 0..100".into());
        }
        if self.battery.hibernate_after_minutes > 10080 {
            return Err(
                "battery.hibernate_after_minutes must be 0..10080 (0 means plain suspend)".into(),
            );
        }
        for (key, value) in [
            ("profile_on_battery", &self.battery.profile_on_battery),
            ("profile_on_ac", &self.battery.profile_on_ac),
        ] {
            let v = value.trim();
            if !(v.is_empty() || v == "keep" || POWER_PROFILES.contains(&v)) {
                return Err(format!(
                    "battery.{key} must be performance, balanced, power-saver, keep or \"\""
                )
                .into());
            }
        }
        if !matches!(
            self.nightlight.mode.as_str(),
            "manual" | "fixed" | "solar" | "gradual"
        ) {
            return Err("nightlight.mode must be gradual, solar, fixed or manual".into());
        }
        if parse_clock(&self.nightlight.on).is_none() || parse_clock(&self.nightlight.off).is_none()
        {
            return Err("nightlight.on/off must be HH:MM".into());
        }
        if parse_clock(&self.nightlight.not_before).is_none()
            || parse_clock(&self.nightlight.deepest_at).is_none()
        {
            return Err("nightlight.not_before/deepest_at must be HH:MM".into());
        }
        if self.brightness.step == 0 || self.brightness.step > 50 {
            return Err("brightness.step must be between 1 and 50".into());
        }
        self.scratchpad.validate()?;
        self.studio.validate()?;
        for r in &self.rules {
            if r.class.is_empty() {
                return Err("rules entries need a class".into());
            }
        }
        if !["smart", "fill", "fit", "stretch", "center"].contains(&self.wallpaper.scale.as_str()) {
            return Err("wallpaper.scale must be smart, fill, fit, stretch or center".into());
        }
        if self.wallpaper.rotation_minutes > 100_000 {
            return Err("wallpaper.rotation_minutes is too large".into());
        }
        if !["art", "signature"].contains(&self.wallpaper.theme_style.as_str()) {
            return Err("wallpaper.theme_style must be art or signature".into());
        }
        if self.wallpaper.follow_theme && self.wallpaper.theme_dir.trim().is_empty() {
            return Err("wallpaper.theme_dir must not be empty when follow_theme is true".into());
        }
        if self.autostart.settle_seconds > 60 {
            return Err("autostart.settle_seconds must be at most 60".into());
        }
        if self.autostart.return_workspace > 10 {
            return Err("autostart.return_workspace must be between 0 and 10".into());
        }
        if !(500..=30_000).contains(&self.autostart.window_timeout_ms) {
            return Err("autostart.window_timeout_ms must be between 500 and 30000".into());
        }
        for (key, value) in [
            ("wait_terminal_ms", self.autostart.wait_terminal_ms),
            ("wait_browser_ms", self.autostart.wait_browser_ms),
            ("wait_chat_ms", self.autostart.wait_chat_ms),
            ("wait_other_ms", self.autostart.wait_other_ms),
        ] {
            if value > AUTOSTART_WAIT_MAX_MS {
                return Err(format!("autostart.{key} must be between 0 and 30000").into());
            }
        }
        let waits = self
            .autostart
            .apps
            .iter()
            .map(|a| ("autostart.apps", a))
            .chain(
                self.recipes
                    .iter()
                    .flat_map(|r| r.apps.iter().map(|a| ("recipes.apps", a))),
            );
        for (section, app) in waits {
            if app
                .wait_after_ms
                .is_some_and(|ms| ms > AUTOSTART_WAIT_MAX_MS)
            {
                return Err(format!("{section} wait_after_ms must be between 0 and 30000").into());
            }
        }
        for recipe in &self.recipes {
            if recipe.name.trim().is_empty() {
                return Err("recipe name must not be empty".into());
            }
            for app in &recipe.apps {
                if app.workspace == 0 || app.workspace > 10 {
                    return Err("recipe workspace must be between 1 and 10".into());
                }
                if app.command.is_empty() {
                    return Err("recipe command must not be empty".into());
                }
            }
        }
        for app in &self.autostart.apps {
            if !(1..=10).contains(&app.workspace) {
                return Err("autostart.apps workspace must be between 1 and 10".into());
            }
            if app.command.is_empty() {
                return Err("autostart.apps command must not be empty".into());
            }
        }
        if !(1..=99).contains(&self.bar.disk_warn) {
            return Err("bar.disk_warn must be between 1 and 99".into());
        }
        if self.bar.tags.len() > 10 {
            return Err("bar.tags has more than ten entries".into());
        }
        for m in &self.bar.modules {
            // The bar owns this list; the window manager only has to accept
            // it. Keeping its own copy meant every new bar module, `pulse` in
            // 0.14.0, was a config the window manager refused, and a session
            // that did not start. Anything a bar module resembles passes.
            if m.is_empty() || !m.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                return Err(format!("unknown bar module {m:?}").into());
            }
        }
        for (name, format) in [
            ("date_format", &self.bar.date_format),
            ("time_format", &self.bar.time_format),
        ] {
            // Match NIRUBAR: token parsing alone accepts parse-only
            // directives such as %#z. Exercise formatting through a fallible
            // sink so both programs reject the same clock formats.
            if format.is_empty()
                || write!(
                    &mut String::new(),
                    "{}",
                    chrono::Local::now().format(format)
                )
                .is_err()
            {
                return Err(format!("bar.{name} must be a valid nonempty strftime format").into());
            }
        }
        for binding in &self.keys {
            let steps = crate::bindings::parse_sequence(&binding.keys)?;
            crate::bindings::parse_action(&binding.action)?;
            if let Some(mode) = binding.mode.as_deref() {
                if mode != "default" && !crate::bindings::valid_mode_name(mode) {
                    return Err(format!(
                        "keys {:?}: mode {mode:?} must be lower-case letters, digits, - and _",
                        binding.keys
                    )
                    .into());
                }
                if steps.len() > 1 {
                    return Err(format!(
                        "keys {:?}: a key in a mode is one key, not a chord",
                        binding.keys
                    )
                    .into());
                }
            }
        }
        Ok(())
    }
}

/// Read the small, versioned appearance contract. Invalid or unsupported
/// files are ignored with one diagnostic: the current theme keeps working.
fn appearance_value() -> Option<toml::Value> {
    let path = directory().join("appearance.toml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("niruwm: {}: {e}", path.display());
            return None;
        }
    };
    let value: toml::Value = match text.parse() {
        Ok(value) => value,
        Err(e) => {
            eprintln!("niruwm: {}: {e}", path.display());
            return None;
        }
    };
    if value.get("schema").and_then(|v| v.as_integer()) != Some(1) {
        eprintln!("niruwm: {}: unsupported appearance schema", path.display());
        return None;
    }
    if let Some(colors) = value.get("colors") {
        let Some(colors) = colors.as_table() else {
            eprintln!("niruwm: {}: colors must be a table", path.display());
            return None;
        };
        for colour in colors.values() {
            let Some(text) = colour.as_str() else {
                eprintln!("niruwm: {}: colours must be strings", path.display());
                return None;
            };
            if Theme::pixel(text).is_err() {
                eprintln!("niruwm: {}: invalid colour {text:?}", path.display());
                return None;
            }
        }
    }
    if let Some(size) = value.get("font").and_then(|font| font.get("size")) {
        if !size
            .as_float()
            .is_some_and(|size| size.is_finite() && size > 0.0)
        {
            eprintln!("niruwm: {}: font.size must be positive", path.display());
            return None;
        }
    }
    if let Some(motion) = value.get("motion").and_then(|motion| motion.get("reduced")) {
        if motion.as_bool().is_none() {
            eprintln!("niruwm: {}: motion.reduced must be boolean", path.display());
            return None;
        }
    }
    Some(value)
}

fn appearance_colour(value: &toml::Value, key: &str) -> Option<String> {
    value.get("colors")?.get(key)?.as_str().map(str::to_string)
}

fn appearance_font_size(value: &toml::Value) -> Option<f32> {
    value.get("font")?.get("size")?.as_float().map(|v| v as f32)
}

fn appearance_font_path(value: &toml::Value) -> Option<String> {
    value.get("font")?.get("path")?.as_str().map(str::to_string)
}

fn appearance_spacing(value: &toml::Value, key: &str) -> Option<u16> {
    value
        .get("spacing")?
        .get(key)?
        .as_integer()
        .and_then(|n| u16::try_from(n).ok())
}

fn apply_appearance_defaults(cfg: &mut Config, file: &toml::Value) {
    let Some(appearance) = appearance_value() else {
        return;
    };
    if file.get("font_size").is_none() {
        if let Some(size) = appearance_font_size(&appearance) {
            cfg.font_size = size;
        }
    }
    if file.get("font_path").is_none() {
        if let Some(path) = appearance_font_path(&appearance) {
            cfg.font_path = Some(path);
        }
    }
    if file.get("gap").is_none() {
        if let Some(gap) = appearance_spacing(&appearance, "gap") {
            cfg.gap = gap;
        }
    }
    if file.get("border_width").is_none() {
        if let Some(width) = appearance
            .get("focus")
            .and_then(|focus| focus.get("width"))
            .and_then(|width| width.as_integer())
            .and_then(|width| u16::try_from(width).ok())
            .or_else(|| appearance_spacing(&appearance, "border_width"))
        {
            cfg.border_width = width;
        }
    }
    if file.get("bar_height").is_none() {
        if let Some(height) = appearance_spacing(&appearance, "bar_height") {
            cfg.bar_height = height;
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub name: String,
    pub background: String,
    pub foreground: String,
    pub muted: String,
    pub border: String,
    pub focus: String,
    /// The attention colour (a window that asked for attention, its
    /// workspace cell in the bar). Optional: the built-in themes keep theirs
    /// in `builtin_urgent`, so a theme file without it stays valid for every
    /// program that reads the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub urgent: Option<String>,
}

/// The attention colour of each built-in theme. Kept in code rather than in
/// the theme files: those are also read by programs that refuse unknown keys.
pub fn builtin_urgent(theme: &str) -> Option<&'static str> {
    Some(match theme {
        "niru-noir" => "d7b36a",
        "niru-nord" => "ebcb8b",
        "niru-satie" => "d4a35a",
        "niru-carl-larsson" => "b7791f",
        "niru-forest-vigil" => "d9a441",
        "niru-blood-of-urdr" => "e0a84e",
        "niru-root-and-stone" => "d9822b",
        "niru-blue-horizon" => "e5b567",
        "niru-the-norns" => "d6a55c",
        "niru-winter-nights" => "e09a5f",
        _ => return None,
    })
}

/// An amber that reads on `background`, for a user theme without its own
/// attention colour: darker on light themes, softer on dark ones.
pub fn derived_urgent(background: u32) -> u32 {
    let (r, g, b) = (
        (background >> 16) & 0xff,
        (background >> 8) & 0xff,
        background & 0xff,
    );
    let luminance = (2126 * r + 7152 * g + 722 * b) / 10_000;
    if luminance > 140 {
        0xb7791f
    } else {
        0xd7b36a
    }
}

impl Theme {
    /// The attention colour for theme `id`: the theme file's own `urgent`,
    /// then `[colors] urgent` or `warning` in appearance.toml (built-in
    /// themes only, like every other appearance colour), then the built-in
    /// value, then an amber derived from the background.
    pub fn urgent_pixel(&self, id: &str) -> u32 {
        if let Some(pixel) = self.urgent.as_deref().and_then(|c| Self::pixel(c).ok()) {
            return pixel;
        }
        let user_file = directory().join("themes").join(format!("{id}.toml"));
        if !user_file.exists() {
            if let Some(appearance) = appearance_value() {
                for key in ["urgent", "warning"] {
                    if let Some(pixel) =
                        appearance_colour(&appearance, key).and_then(|c| Self::pixel(&c).ok())
                    {
                        return pixel;
                    }
                }
            }
        }
        if let Some(pixel) = builtin_urgent(id).and_then(|c| Self::pixel(c).ok()) {
            return pixel;
        }
        derived_urgent(Self::pixel(&self.background).unwrap_or(0))
    }

    pub fn load(name: &str) -> Result<Self> {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("Invalid theme name".into());
        }
        // Built-in themes are compiled in, so the four that ship always work
        // even before the installer has copied anything. A file of the same
        // name in ~/.config/niruwm/themes takes precedence, so a user can
        // tweak a built-in one.
        let user_file = directory().join("themes").join(format!("{name}.toml"));
        let text = match (name, user_file.exists()) {
            ("niru-noir", false) => include_str!("../themes/niru-noir.toml").to_string(),
            ("niru-nord", false) => include_str!("../themes/niru-nord.toml").to_string(),
            ("niru-satie", false) => include_str!("../themes/niru-satie.toml").to_string(),
            ("niru-carl-larsson", false) => {
                include_str!("../themes/niru-carl-larsson.toml").to_string()
            }
            ("niru-forest-vigil", false) => {
                include_str!("../themes/niru-forest-vigil.toml").to_string()
            }
            ("niru-blood-of-urdr", false) => {
                include_str!("../themes/niru-blood-of-urdr.toml").to_string()
            }
            ("niru-root-and-stone", false) => {
                include_str!("../themes/niru-root-and-stone.toml").to_string()
            }
            ("niru-blue-horizon", false) => {
                include_str!("../themes/niru-blue-horizon.toml").to_string()
            }
            ("niru-the-norns", false) => include_str!("../themes/niru-the-norns.toml").to_string(),
            ("niru-winter-nights", false) => {
                include_str!("../themes/niru-winter-nights.toml").to_string()
            }
            _ => fs::read_to_string(&user_file)?,
        };
        let mut theme: Self = toml::from_str(&text)?;
        if !user_file.exists() {
            if let Some(appearance) = appearance_value() {
                for (field, key) in [
                    (&mut theme.background, "background"),
                    (&mut theme.foreground, "foreground"),
                    (&mut theme.muted, "muted"),
                    (&mut theme.border, "border"),
                    (&mut theme.focus, "focus"),
                ] {
                    if let Some(colour) = appearance_colour(&appearance, key) {
                        *field = colour;
                    }
                }
            }
        }
        for s in [
            &theme.background,
            &theme.foreground,
            &theme.muted,
            &theme.border,
            &theme.focus,
        ] {
            Self::pixel(s)?;
        }
        if let Some(urgent) = &theme.urgent {
            Self::pixel(urgent)?;
        }
        Ok(theme)
    }

    /// The themes that ship with the programs.
    #[allow(dead_code)] // listed by niructl
    pub fn builtin() -> &'static [&'static str] {
        &[
            "niru-noir",
            "niru-nord",
            "niru-satie",
            "niru-carl-larsson",
            "niru-forest-vigil",
            "niru-blood-of-urdr",
            "niru-root-and-stone",
            "niru-blue-horizon",
            "niru-the-norns",
            "niru-winter-nights",
        ]
    }

    pub fn pixel(s: &str) -> Result<u32> {
        if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Theme colours must be six hex digits".into());
        }
        Ok(u32::from_str_radix(s, 16)?)
    }
}

/// Write the effective configuration to stdout.
///
/// People ask "what is actually in effect?" when a value comes from the
/// built-in defaults rather than from their file. This prints the merged result
/// with a comment for the built-in themes and the current theme name.
#[allow(dead_code)] // used by niruwm --dump-config
/// Replace the shared configuration with the shipped example, keeping a
/// backup of the previous file. This removes obsolete alpha keys as well as
/// user overrides; callers must make that explicit to the user.
pub fn reset_to_example() -> Result<(PathBuf, Option<PathBuf>)> {
    let path = directory().join("config.toml");
    let original = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let parent = path.parent().ok_or("configuration directory is missing")?;
    fs::create_dir_all(parent)?;
    let backup = if original.is_some() {
        history_record(original.as_deref().unwrap_or(""));
        let backup = PathBuf::from(format!("{}.niruwm-backup", path.display()));
        fs::write(&backup, original.as_deref().unwrap_or(""))?;
        Some(backup)
    } else {
        None
    };
    let temp = parent.join(format!(".config.toml.{}", std::process::id()));
    fs::write(&temp, include_str!("../config.example.toml"))?;
    fs::rename(&temp, &path)?;
    Ok((path, backup))
}

#[allow(dead_code)] // used by niruwm --dump-config
pub fn dump() -> Result<String> {
    let c = Config::load()?;
    let mut out = String::from("# NIRUWM effective configuration\n");
    out.push_str("# Every value below is what the programs are using now.\n");
    out.push_str("# Reload after editing the real file with: niructl reload\n\n");
    out.push_str(&format!("theme = {:?}\n", c.theme));
    out.push_str(&format!("gap = {}\n", c.gap));
    out.push_str(&format!("smart_gaps = {}\n", c.smart_gaps));
    out.push_str(&format!("border_width = {}\n", c.border_width));
    out.push_str(&format!("bar_height = {}\n", c.bar_height));
    out.push_str(&format!("master_ratio = {}\n", c.master_ratio));
    out.push_str(&format!("terminal = {:?}\n", c.terminal));
    out.push_str(&format!("browser = {:?}\n", c.browser));
    out.push_str(&format!("launcher = {:?}\n", c.launcher));
    out.push_str(&format!("font_size = {}\n\n", c.font_size));
    out.push_str("[monitors]\n");
    out.push_str(&format!("workspaces = {}\n", c.monitors.workspaces));
    for p in &c.monitors.profiles {
        out.push_str(&format!(
            "# profile {}: {:?} primary={}\n",
            p.name, p.workspaces, p.primary
        ));
    }
    out.push_str("\n[scroll]\n");
    out.push_str(&format!("animation_ms = {}\n", c.scroll.animation_ms));
    out.push_str(&format!("center = {:?}\n", c.scroll.center));
    out.push_str("\n[wallpaper]\n");
    out.push_str(&format!("enabled = {}\n", c.wallpaper.enabled));
    out.push_str(&format!("dir = {:?}\n", c.wallpaper.dir));
    out.push_str(&format!("mode = {:?}\n", c.wallpaper.mode));
    out.push_str(&format!("scale = {:?}\n", c.wallpaper.scale));
    out.push_str(&format!("follow_theme = {}\n", c.wallpaper.follow_theme));
    out.push_str(&format!("theme_dir = {:?}\n", c.wallpaper.theme_dir));
    out.push_str(&format!("theme_style = {:?}\n", c.wallpaper.theme_style));
    out.push_str(&format!(
        "rotation_minutes = {}\n",
        c.wallpaper.rotation_minutes
    ));
    for o in &c.wallpaper.outputs {
        out.push_str(&format!(
            "# output {}: mode={} file={:?} scale={:?}\n",
            o.output, o.mode, o.file, o.scale
        ));
    }
    out.push_str("\n[autostart]\n");
    out.push_str(&format!("enabled = {}\n", c.autostart.enabled));
    out.push_str(&format!(
        "settle_seconds = {}\n",
        c.autostart.settle_seconds
    ));
    out.push_str(&format!(
        "return_workspace = {}\n",
        c.autostart.return_workspace
    ));
    out.push_str(&format!(
        "wait_terminal_ms = {}\nwait_browser_ms = {}\nwait_chat_ms = {}\nwait_other_ms = {}\n",
        c.autostart.wait_terminal_ms,
        c.autostart.wait_browser_ms,
        c.autostart.wait_chat_ms,
        c.autostart.wait_other_ms
    ));
    for app in &c.autostart.apps {
        out.push_str(&format!(
            "# workspace {}: {:?}\n",
            app.workspace, app.command
        ));
    }
    out.push_str("\n[nightlight]\n");
    out.push_str(&format!("latitude = {}\n", c.nightlight.latitude));
    out.push_str(&format!("longitude = {}\n", c.nightlight.longitude));
    out.push_str(&format!("temperature = {}\n", c.nightlight.temperature));
    out.push_str(&format!("mode = {:?}\n", c.nightlight.mode));
    out.push_str(&format!("on = {:?}\n", c.nightlight.on));
    out.push_str(&format!("off = {:?}\n", c.nightlight.off));
    out.push_str(&format!(
        "day_temperature = {}\n",
        c.nightlight.day_temperature
    ));
    out.push_str(&format!(
        "start_temperature = {}\n",
        c.nightlight.start_temperature
    ));
    out.push_str(&format!("not_before = {:?}\n", c.nightlight.not_before));
    out.push_str(&format!("deepest_at = {:?}\n", c.nightlight.deepest_at));
    out.push_str("\n[brightness]\n");
    out.push_str(&format!("device = {:?}\n", c.brightness.device));
    out.push_str(&format!("step = {}\n", c.brightness.step));
    out.push_str(&format!(
        "dim_below_floor = {}\n",
        c.brightness.dim_below_floor
    ));
    out.push_str("\n[scratchpad]\n");
    out.push_str("# Super+Shift+S shows or hides this one.\n");
    out.push_str(&format!("command = {:?}\n", c.scratchpad.command));
    out.push_str(&format!("width = {}\n", c.scratchpad.width));
    out.push_str(&format!("height = {}\n", c.scratchpad.height));
    out.push_str(&format!(
        "hide_on_focus_loss = {}\n",
        c.scratchpad.hide_on_focus_loss
    ));
    for slot in &c.scratchpad.slots {
        out.push_str(&format!(
            "\n[[scratchpad.slot]] # Super+Alt+{}\n",
            slot.number
        ));
        out.push_str(&format!("number = {}\n", slot.number));
        if !slot.command.is_empty() {
            out.push_str(&format!("command = {:?}\n", slot.command));
        }
        let (width, height) = c.scratchpad.size_for(slot.number);
        out.push_str(&format!("width = {width}\nheight = {height}\n"));
    }
    out.push_str("\n[bar]\n");
    out.push_str(&format!("modules = {:?}\n", c.bar.modules));
    out.push_str(&format!(
        "follow_default_modules = {}\n",
        c.bar.follow_default_modules
    ));
    out.push_str(&format!("disk_warn = {}\n", c.bar.disk_warn));
    out.push_str(&format!("mode_visibility = {:?}\n", c.bar.mode_visibility));
    out.push_str(&format!("tags = {:?}\n", c.bar.tags));
    out.push_str(&format!("date_format = {:?}\n", c.bar.date_format));
    out.push_str(&format!("time_format = {:?}\n", c.bar.time_format));
    out.push_str(&format!("icons = {}\n", c.bar.icons));
    out.push_str(&format!("popups = {}\n", c.bar.popups));
    out.push_str(&format!(
        "popup_timeout_seconds = {}\n\n",
        c.bar.popup_timeout_seconds
    ));
    out.push_str(&format!(
        "# {} key bindings in effect\n",
        c.effective_keys().len()
    ));
    for k in c.effective_keys() {
        out.push_str(&format!(
            "[[keys]]\nkeys = {:?}\naction = {:?}\n\n",
            k.keys, k.action
        ));
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ThemePreferences {
    #[serde(default)]
    hidden: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub overridden: bool,
    pub hidden: bool,
    pub valid: bool,
    pub error: Option<String>,
    pub colors: Option<Theme>,
    pub wallpaper: Option<String>,
    pub wallpaper_available: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ThemeCatalog {
    pub schema: u32,
    pub active: String,
    pub themes: Vec<ThemeEntry>,
    pub hidden: Vec<String>,
    pub appearance_overrides: bool,
    pub follow_theme: bool,
    pub theme_dir: String,
    /// `art` or `signature` (see `WallpaperConfig::theme_style`).
    pub theme_style: String,
}

fn theme_preferences_path() -> PathBuf {
    directory().join("theme-preferences.toml")
}

fn read_theme_preferences() -> ThemePreferences {
    fs::read_to_string(theme_preferences_path())
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_theme_preferences(prefs: &ThemePreferences) -> Result<()> {
    let path = theme_preferences_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("new");
    fs::write(&temp, toml::to_string_pretty(prefs)?)?;
    fs::rename(temp, path)?;
    Ok(())
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        return home.join(rest);
    }
    PathBuf::from(path)
}

/// The picture file names a theme may have, in the order they are tried:
/// the Signature picture first when that style is chosen, then the artwork.
pub fn theme_wallpaper_names(slug: &str, style: &str) -> Vec<String> {
    let mut names = Vec::new();
    if style == "signature" {
        for suffix in ["4k.png", "8k.png", "png"] {
            names.push(format!("nirux-wallpaper-signature-{slug}-{suffix}"));
        }
    }
    for suffix in ["4k.png", "8k.png", "png"] {
        names.push(format!("nirux-wallpaper-{slug}-{suffix}"));
    }
    names
}

fn theme_wallpaper(id: &str, theme_dir: &Path, style: &str) -> Option<PathBuf> {
    let short = id.strip_prefix("niru-").unwrap_or(id);
    theme_wallpaper_names(short, style)
        .into_iter()
        .map(|name| theme_dir.join(name))
        .find(|path| path.is_file())
}

fn appearance_has_overrides() -> bool {
    appearance_value()
        .as_ref()
        .and_then(|value| value.get("colors"))
        .and_then(|colors| colors.as_table())
        .map(|table| {
            table.keys().any(|key| {
                matches!(
                    key.as_str(),
                    "background" | "foreground" | "muted" | "border" | "focus" | "accent"
                )
            })
        })
        .unwrap_or(false)
}

fn user_theme_ids() -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(directory().join("themes"))
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
                return None;
            }
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .filter(|id| !id.is_empty())
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn all_theme_ids() -> Vec<String> {
    let mut ids: Vec<String> = Theme::builtin()
        .iter()
        .map(|id| (*id).to_string())
        .collect();
    for id in user_theme_ids() {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// The complete effective theme catalogue, including hidden and invalid user
/// files. A malformed user file is an entry with an error, not a failed list.
pub fn theme_catalog() -> ThemeCatalog {
    let prefs = read_theme_preferences();
    let cfg = Config::load().unwrap_or_default();
    let theme_dir = expand_home(&cfg.wallpaper.theme_dir);
    let mut themes = Vec::new();
    for id in all_theme_ids() {
        let builtin = Theme::builtin().contains(&id.as_str());
        let user_file = directory().join("themes").join(format!("{id}.toml"));
        let overridden = user_file.is_file() && builtin;
        let hidden = prefs.hidden.iter().any(|name| name == &id);
        let wallpaper = theme_wallpaper(&id, &theme_dir, &cfg.wallpaper.theme_style);
        match Theme::load(&id) {
            Ok(colors) => themes.push(ThemeEntry {
                name: colors.name.clone(),
                id,
                builtin,
                overridden,
                hidden,
                valid: true,
                error: None,
                colors: Some(colors),
                wallpaper_available: wallpaper.is_some(),
                wallpaper: wallpaper.map(|path| path.display().to_string()),
            }),
            Err(error) => themes.push(ThemeEntry {
                name: id.clone(),
                id,
                builtin,
                overridden,
                hidden,
                valid: false,
                error: Some(error.to_string()),
                colors: None,
                wallpaper_available: wallpaper.is_some(),
                wallpaper: wallpaper.map(|path| path.display().to_string()),
            }),
        }
    }
    ThemeCatalog {
        schema: 1,
        active: cfg.theme,
        themes,
        hidden: prefs.hidden,
        appearance_overrides: appearance_has_overrides(),
        follow_theme: cfg.wallpaper.follow_theme,
        theme_dir: cfg.wallpaper.theme_dir,
        theme_style: cfg.wallpaper.theme_style,
    }
}

fn valid_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn theme_lock(dir: &Path) -> Result<fs::File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    fs::create_dir_all(dir)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(".operation.lock"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("another theme operation is running".into());
    }
    Ok(file)
}

/// Stage every write before committing any destination. Backup files stay beside
/// their destinations so rollback uses atomic renames even across filesystems.
fn theme_transaction(changes: Vec<(PathBuf, Option<Vec<u8>>)>) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    struct Prepared {
        target: PathBuf,
        staged: PathBuf,
        backup: PathBuf,
        had: bool,
        write: bool,
    }
    struct Cleanup(Vec<Prepared>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for item in &self.0 {
                let _ = fs::remove_file(&item.staged);
                let _ = fs::remove_file(&item.backup);
            }
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let mut prepared = Cleanup(Vec::new());
    for (target, data) in changes {
        let metadata = match fs::symlink_metadata(&target) {
            Ok(meta) if meta.file_type().is_file() => Some(meta),
            Ok(_) => return Err("theme destination must be a regular file, not a symlink".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let parent = target.parent().ok_or("missing theme directory")?;
        let index = prepared.0.len();
        let staged = parent.join(format!(".niru-theme-{nonce}-{index}.new"));
        let backup = parent.join(format!(".niru-theme-{nonce}-{index}.bak"));
        prepared.0.push(Prepared {
            target,
            staged,
            backup,
            had: metadata.is_some(),
            write: data.is_some(),
        });
        let item = prepared.0.last().unwrap();
        if let Some(data) = data {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&item.staged)?;
            file.write_all(&data)?;
            if let Some(meta) = &metadata {
                file.set_permissions(meta.permissions())?;
            }
            file.sync_all()?;
        }
        if metadata.is_some() {
            fs::copy(&item.target, &item.backup)?;
        }
    }
    for (index, item) in prepared.0.iter().enumerate() {
        let result = if item.write {
            fs::rename(&item.staged, &item.target)
        } else if item.had {
            fs::remove_file(&item.target)
        } else {
            Ok(())
        };
        if let Err(error) = result {
            let mut rollback_failed = false;
            for old in prepared.0[..index].iter().rev() {
                if old.had {
                    rollback_failed |= fs::rename(&old.backup, &old.target).is_err();
                } else {
                    rollback_failed |= fs::remove_file(&old.target).is_err();
                }
            }
            if rollback_failed {
                // Retain backups for manual recovery rather than deleting them.
                std::mem::forget(prepared);
                return Err(
                    format!("theme commit failed ({error}); recovery backups retained").into(),
                );
            }
            return Err(error.into());
        }
    }
    Ok(())
}

fn validate_theme_png(bytes: &[u8]) -> Result<()> {
    if bytes.len() > 256 * 1024 * 1024 {
        return Err("theme PNG is too large".into());
    }
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    if info.width == 0
        || info.height == 0
        || u64::from(info.width) * u64::from(info.height) > 80_000_000
    {
        return Err("theme PNG dimensions are unsupported".into());
    }
    let mut pixels = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut pixels)?;
    Ok(())
}

/// Import a validated theme file. Built-in ids are protected unless the user
/// already has an override. An optional PNG wallpaper can be copied into the
/// configured theme directory and is recorded for safe removal.
pub fn theme_import(
    source: &Path,
    id: Option<&str>,
    wallpaper: Option<&Path>,
    replace: bool,
) -> Result<String> {
    let text = fs::read_to_string(source)?;
    let theme: Theme = toml::from_str(&text)?;
    for colour in [
        &theme.background,
        &theme.foreground,
        &theme.muted,
        &theme.border,
        &theme.focus,
    ] {
        Theme::pixel(colour)?;
    }
    let id = id
        .map(str::to_string)
        .or_else(|| {
            source
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
        })
        .ok_or("the theme file needs a name")?;
    if !valid_theme_id(&id) {
        return Err("theme id must use letters, digits, - and _".into());
    }
    let dir = directory().join("themes");
    let _guard = theme_lock(&dir)?;
    let target = dir.join(format!("{id}.toml"));
    let builtin = Theme::builtin().contains(&id.as_str());
    if builtin && !target.is_file() {
        return Err(format!("{id} is a built-in theme; choose another id").into());
    }
    if target.is_file() && !replace {
        return Err(format!("a user theme named {id} already exists").into());
    }
    let mut changes = Vec::new();
    if let Some(wallpaper) = wallpaper {
        let bytes = fs::read(wallpaper)?;
        validate_theme_png(&bytes)?;
        let cfg = Config::load().unwrap_or_default();
        let theme_dir = expand_home(&cfg.wallpaper.theme_dir);
        fs::create_dir_all(&theme_dir)?;
        let short = id.strip_prefix("niru-").unwrap_or(&id);
        let name = format!("nirux-wallpaper-{short}-4k.png");
        let target_wallpaper = theme_dir.join(&name);
        if target_wallpaper.exists() && !replace {
            return Err(format!("wallpaper {name} already exists").into());
        }
        // Replace only bytes this theme already owns. A user's manual edit or a
        // legacy file without a matching sidecar is never overwritten.
        if target_wallpaper.exists() {
            use sha2::{Digest, Sha256};
            let owned = fs::read_to_string(dir.join(format!("{id}.assets")))
                .ok()
                .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
                .filter(|value| value.get("wallpaper").and_then(|v| v.as_str()) == Some(&name))
                .and_then(|value| {
                    value
                        .get("sha256")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                })
                .and_then(|expected| {
                    fs::read(&target_wallpaper)
                        .ok()
                        .map(|current| format!("{:x}", Sha256::digest(&current)) == expected)
                })
                .unwrap_or(false);
            if !owned {
                return Err(format!(
                    "existing wallpaper {name} is not owned by this theme; choose another id"
                )
                .into());
            }
        }
        // Never replace a wallpaper recorded by another theme, even with --replace.
        for entry in fs::read_dir(&dir)?.flatten() {
            if entry.path().extension().and_then(|ext| ext.to_str()) != Some("assets")
                || entry.path() == dir.join(format!("{id}.assets"))
            {
                continue;
            }
            if fs::read_to_string(entry.path())
                .ok()
                .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
                .and_then(|value| {
                    value
                        .get("wallpaper")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                })
                .as_deref()
                == Some(&name)
            {
                return Err("wallpaper is shared with another theme; choose another id".into());
            }
        }
        let assets = dir.join(format!("{id}.assets"));
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let assets_text = format!("schema = 1\nwallpaper = \"{name}\"\nsha256 = \"{hash}\"\n");
        changes.push((target_wallpaper, Some(bytes)));
        changes.push((assets, Some(assets_text.into_bytes())));
    }
    // Publish the catalogue entry last, after its assets are ready.
    changes.push((target, Some(text.into_bytes())));
    theme_transaction(changes)?;
    Ok(id)
}

pub fn theme_remove(id: &str) -> Result<()> {
    if !valid_theme_id(id) {
        return Err("invalid theme id".into());
    }
    let _guard = theme_lock(&directory().join("themes"))?;
    if Theme::builtin().contains(&id) {
        let user_file = directory().join("themes").join(format!("{id}.toml"));
        if !user_file.is_file() {
            return Err(format!("{id} is a bundled theme; hide it instead").into());
        }
    }
    if Config::load().map(|cfg| cfg.theme == id).unwrap_or(false) {
        return Err("choose another theme before removing the active one".into());
    }
    let user_file = directory().join("themes").join(format!("{id}.toml"));
    if !user_file.is_file() {
        return Err(format!("no user theme named {id}").into());
    }
    let assets = directory().join("themes").join(format!("{id}.assets"));
    // Remove only an image this theme imported, still matching its recorded
    // hash, not a symlink, and not referenced by another theme. Legacy,
    // externally modified and shared images are retained.
    let owned_wallpaper = fs::read_to_string(&assets)
        .ok()
        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
        .and_then(|value| {
            let name = value.get("wallpaper")?.as_str()?;
            let expected = value.get("sha256")?.as_str()?;
            let path = Path::new(name);
            if path.components().count() != 1 || name == "." || name == ".." {
                return None;
            }
            let cfg = Config::load().unwrap_or_default();
            let theme_dir = expand_home(&cfg.wallpaper.theme_dir);
            let target = theme_dir.join(name);
            let meta = fs::symlink_metadata(&target).ok()?;
            if !meta.file_type().is_file() {
                return None;
            }
            use sha2::{Digest, Sha256};
            let actual = format!("{:x}", Sha256::digest(fs::read(&target).ok()?));
            if actual != expected {
                return None;
            }
            let shared = fs::read_dir(directory().join("themes"))
                .ok()?
                .flatten()
                .filter(|entry| entry.path() != assets)
                .filter(|entry| {
                    entry.path().extension().and_then(|ext| ext.to_str()) == Some("assets")
                })
                .any(|entry| {
                    fs::read_to_string(entry.path())
                        .ok()
                        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
                        .and_then(|value| {
                            value
                                .get("wallpaper")
                                .and_then(|v| v.as_str())
                                .map(str::to_owned)
                        })
                        .as_deref()
                        == Some(name)
                });
            (!shared).then_some(target)
        });
    let mut changes = vec![(user_file, None), (assets, None)];
    if let Some(path) = owned_wallpaper {
        changes.push((path, None));
    }
    let prefs_path = theme_preferences_path();
    if prefs_path.exists() {
        let mut doc: toml_edit::DocumentMut = fs::read_to_string(&prefs_path)?.parse()?;
        if let Some(hidden) = doc.get("hidden").and_then(|item| item.as_array()) {
            let mut next = toml_edit::Array::new();
            for value in hidden.iter().filter(|value| value.as_str() != Some(id)) {
                next.push(value.clone());
            }
            doc["hidden"] = toml_edit::value(next);
        }
        changes.push((prefs_path, Some(doc.to_string().into_bytes())));
    }
    theme_transaction(changes)?;
    Ok(())
}

/// Hide a bundled theme without deleting package/generation files. At least
/// one visible theme and a non-active target are required.
pub fn theme_hide(id: &str, hide: bool) -> Result<()> {
    if !all_theme_ids().iter().any(|name| name == id) {
        return Err(format!("unknown theme: {id}").into());
    }
    let mut prefs = read_theme_preferences();
    if hide {
        if Config::load().map(|cfg| cfg.theme == id).unwrap_or(false) {
            return Err("apply another theme before hiding the active one".into());
        }
        let visible = all_theme_ids()
            .iter()
            .filter(|name| !prefs.hidden.iter().any(|hidden| hidden == *name))
            .count();
        if visible <= 1 {
            return Err("at least one theme must remain visible".into());
        }
        if !prefs.hidden.iter().any(|name| name == id) {
            prefs.hidden.push(id.to_string());
        }
    } else {
        prefs.hidden.retain(|name| name != id);
    }
    write_theme_preferences(&prefs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_numbered_from_one_next_to_a_recipe_is_warned_about() {
        let text = "[[rules]]\nclass = \"thunderbird\"\nworkspace = 8\n\n\
                    [[recipes]]\nname = \"mail\"\n[[recipes.apps]]\nworkspace = 8\n\
                    class = \"thunderbird\"\ncommand = [\"thunderbird\"]\n";
        let w = Config::from_text(text).unwrap().warnings();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("write workspace = 7"), "{}", w[0]);
        let right = text.replacen("workspace = 8", "workspace = 7", 1);
        assert!(Config::from_text(&right).unwrap().warnings().is_empty());
    }

    #[test]
    fn a_typing_error_is_described_in_a_few_words() {
        let text = "theme = \"niru-noir\"\nn# Monitors\n";
        let e = Config::from_text(text).unwrap_err().to_string();
        let short = short_error(&e);
        assert!(short.starts_with("config.toml line 2: "), "{short}");
        assert!(!short.contains('|'), "{short}");
        assert!(Config::from_text("theme = \"niru-noir\"\n").is_ok());
    }

    #[test]
    fn invalid_png_and_failed_staging_do_not_replace_existing_theme() {
        assert!(validate_theme_png(b"\x89PNG\r\n\x1a\ntruncated").is_err());
        let dir = std::env::temp_dir().join(format!("niru-theme-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let theme = dir.join("theme.toml");
        fs::write(&theme, b"original").unwrap();
        let blocked = dir.join("directory");
        fs::create_dir(&blocked).unwrap();
        assert!(theme_transaction(vec![
            (theme.clone(), Some(b"replacement".to_vec())),
            (blocked, Some(b"invalid".to_vec()))
        ])
        .is_err());
        assert_eq!(fs::read(&theme).unwrap(), b"original");
        assert!(fs::read_dir(&dir).unwrap().flatten().all(|entry| !entry
            .file_name()
            .to_string_lossy()
            .starts_with(".niru-theme-")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_symlink_is_not_a_theme_transaction_destination() {
        let dir = std::env::temp_dir().join(format!("niru-theme-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let own = dir.join("own.png");
        let link = dir.join("theme.png");
        fs::write(&own, b"personal image").unwrap();
        std::os::unix::fs::symlink(&own, &link).unwrap();
        assert!(theme_transaction(vec![(link, Some(b"replacement".to_vec()))]).is_err());
        assert_eq!(fs::read(&own).unwrap(), b"personal image");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn defaults_are_minimal() {
        let c = Config::default();
        assert!(c.bar.enabled);
        assert!(c.bar.show_title, "the bar shows the focused window title");
        assert_eq!(c.bar.cell_width, 30);
    }

    #[test]
    fn autostart_waits_have_the_owner_defaults_and_parse() {
        let d = AutostartConfig::default();
        assert_eq!(
            (
                d.wait_terminal_ms,
                d.wait_browser_ms,
                d.wait_chat_ms,
                d.wait_other_ms
            ),
            (1000, 2000, 3000, 0)
        );
        let text = "[autostart]\nwait_terminal_ms = 500\nwait_browser_ms = 0\n\
                    wait_chat_ms = 4000\nwait_other_ms = 100\n\
                    [[autostart.apps]]\nworkspace = 1\ncommand = [\"kitty\"]\n\
                    [[autostart.apps]]\nworkspace = 2\ncommand = [\"x\"]\nwait_after_ms = 1500\n\
                    [[recipes]]\nname = \"r\"\n[[recipes.apps]]\nworkspace = 1\n\
                    command = [\"helium\"]\nwait_after_ms = 0\n";
        let c = Config::from_text(text).unwrap();
        let a = &c.autostart;
        assert_eq!(
            (
                a.wait_terminal_ms,
                a.wait_browser_ms,
                a.wait_chat_ms,
                a.wait_other_ms
            ),
            (500, 0, 4000, 100)
        );
        assert_eq!(a.apps[0].wait_after_ms, None);
        assert_eq!(a.apps[1].wait_after_ms, Some(1500));
        assert_eq!(c.recipes[0].apps[0].wait_after_ms, Some(0));
        // Out of range, per kind and per app, in both sections.
        assert!(Config::from_text("[autostart]\nwait_chat_ms = 30001\n").is_err());
        let long = "[[autostart.apps]]\nworkspace = 1\ncommand = [\"x\"]\nwait_after_ms = 30001\n";
        assert!(Config::from_text(long).is_err());
        let long = "[[recipes]]\nname = \"r\"\n[[recipes.apps]]\nworkspace = 1\n\
                    command = [\"x\"]\nwait_after_ms = 30001\n";
        assert!(Config::from_text(long).is_err());
        // A misspelled key is still refused.
        assert!(Config::from_text("[autostart]\nwait_terminal = 1\n").is_err());
        let typo = "[[autostart.apps]]\nworkspace = 1\ncommand = [\"x\"]\nwait_after = 1\n";
        assert!(Config::from_text(typo).is_err());
    }

    #[test]
    fn tenth_workspace_autostart_values_are_valid() {
        let mut c = Config::default();
        c.autostart.return_workspace = 10;
        c.validate()
            .expect("workspace 10 is valid for return_workspace");
        c.autostart.return_workspace = 11;
        assert!(c.validate().is_err());
    }

    #[test]
    fn only_the_scratchpad_class_matches() {
        let cfg = ScratchpadConfig::default();
        // A kitty marked with --class scratchpad is the scratchpad.
        assert!(cfg.matches_class("scratchpad Scratchpad"));
        // A plain kitty is not.
        assert!(!cfg.matches_class("kitty Kitty"));
        assert!(!cfg.matches_class("org.gnome.Terminal"));
    }

    #[test]
    fn a_scratchpad_stays_shown_on_focus_loss_unless_asked() {
        let c: Config = toml::from_str("[scratchpad]\n").unwrap();
        assert!(!c.scratchpad.hide_on_focus_loss);
        let c: Config = toml::from_str("[scratchpad]\nhide_on_focus_loss = true\n").unwrap();
        assert!(c.scratchpad.hide_on_focus_loss);
    }

    #[test]
    fn old_scratchpad_sections_still_parse() {
        let c: Config = toml::from_str(
            "[scratchpad]\ncommand = [\"kitty\", \"--class\", \"scratchpad\"]\nwidth = 0.5\n",
        )
        .unwrap();
        c.validate().unwrap();
        assert!(c.scratchpad.slots.is_empty());
        assert_eq!(c.scratchpad.size_for(0), (0.5, 0.6));
        assert_eq!(c.scratchpad.size_for(3), (0.5, 0.6));
        assert_eq!(c.scratchpad.command_for(3), None);
    }

    #[test]
    fn numbered_slots_have_their_own_command_size_and_class() {
        let c: Config = toml::from_str(
            "[scratchpad]\n\
             [[scratchpad.slot]]\nnumber = 1\ncommand = [\"kitty\", \"--class\", \"scratch-btop\", \"-e\", \"btop\"]\nwidth = 0.8\n\
             [[scratchpad.slot]]\nnumber = 4\nheight = 0.3\n",
        )
        .unwrap();
        c.validate().unwrap();
        let s = &c.scratchpad;
        assert_eq!(s.size_for(1), (0.8, 0.6));
        assert_eq!(s.size_for(4), (0.6, 0.3));
        assert_eq!(
            s.command_for(4),
            None,
            "a slot without a command only holds sent windows"
        );
        assert!(s.command_for(1).is_some());
        assert_eq!(s.slot_for_class("scratch-btop\0scratch-btop\0"), Some(1));
        assert_eq!(s.slot_for_class("scratchpad\0scratchpad\0"), Some(0));
        assert_eq!(s.slot_for_class("kitty\0kitty\0"), None);
        assert_eq!(s.commands().count(), 2);
    }

    #[test]
    fn an_exact_class_beats_a_partial_one() {
        // `scratchpad-btop` contains `scratchpad`; it must still be slot 2.
        let c: Config = toml::from_str(
            "[[scratchpad.slot]]\nnumber = 2\ncommand = [\"kitty\", \"--class=scratchpad-btop\"]\n",
        )
        .unwrap();
        c.validate().unwrap();
        assert_eq!(
            c.scratchpad.slot_for_class("kitty\0scratchpad-btop\0"),
            Some(2)
        );
        assert_eq!(c.scratchpad.slot_for_class("kitty\0scratchpad\0"), Some(0));
    }

    #[test]
    fn bad_scratchpad_slots_are_explained() {
        for (text, needle) in [
            ("[[scratchpad.slot]]\nnumber = 0\n", "1 to 9"),
            ("[[scratchpad.slot]]\nnumber = 10\n", "1 to 9"),
            (
                "[[scratchpad.slot]]\nnumber = 2\n[[scratchpad.slot]]\nnumber = 2\n",
                "listed twice",
            ),
            (
                "[[scratchpad.slot]]\nnumber = 3\ncommand = [\"btop\"]\n",
                "needs a window class",
            ),
            (
                "[[scratchpad.slot]]\nnumber = 3\ncommand = [\"kitty\", \"--class\", \"scratchpad\"]\n",
                "already used",
            ),
            ("[[scratchpad.slot]]\nnumber = 5\nwidth = 2.0\n", "slot 5: width"),
        ] {
            let c: Config = toml::from_str(text).unwrap();
            let e = c.validate().unwrap_err().to_string();
            assert!(e.contains(needle), "{text:?}: {e}");
        }
        // Unknown keys in a slot are refused, as everywhere else.
        assert!(toml::from_str::<Config>("[[scratchpad.slot]]\nnumber = 1\nkey = 1\n").is_err());
    }

    #[test]
    fn a_command_without_a_class_never_matches() {
        let cfg = ScratchpadConfig {
            command: vec!["kitty".into()],
            ..Default::default()
        };
        assert!(!cfg.matches_class("kitty Kitty"));
    }

    #[test]
    fn mode_visibility_defaults_to_always_and_a_wrong_value_is_not_fatal() {
        let c = Config::from_text("[bar]\nmode_visibility = \"active\"\n").unwrap();
        assert_eq!(c.bar.mode_visibility, "active");
        let c = Config::from_text("[bar]\nmode_visibility = \"sometimes\"\n").unwrap();
        assert_eq!(c.bar.mode_visibility, "always");
        assert_eq!(Config::default().bar.mode_visibility, "always");
        let modules = &Config::default().bar.modules;
        assert_eq!(modules[1], "tabs", "tabs follows workspaces");
    }

    #[test]
    fn every_module_named_in_the_error_is_accepted() {
        // The error message lists the valid modules. If the list and the
        // message disagree, a valid module is rejected with a message that
        // names it as valid, which is exactly what happened with `updates`.
        for module in [
            "workspaces",
            "network",
            "battery",
            "clock",
            "volume",
            "media",
            "updates",
        ] {
            let mut c = Config::default();
            c.bar.modules = vec![module.to_string()];
            c.validate()
                .unwrap_or_else(|e| panic!("{module} should be accepted: {e}"));
        }
    }

    #[test]
    fn only_shaped_module_names_are_accepted() {
        // The bar decides which names exist; the window manager only refuses
        // something that cannot be a module name at all.
        let mut c = Config::default();
        c.bar.modules = vec!["nonsense_future_module".to_string()];
        assert!(c.validate().is_ok());
        c.bar.modules = vec!["/etc/passwd".to_string()];
        assert!(c.validate().is_err());
        c.bar.modules = vec![String::new()];
        assert!(c.validate().is_err());
    }

    #[test]
    fn a_key_in_the_file_replaces_the_default_once() {
        let c = Config {
            keys: vec![crate::bindings::RawBinding {
                keys: "super+Tab".into(),
                action: "shell echo hi".into(),
                description: None,
                mode: None,
            }],
            ..Config::default()
        };
        let table = c.effective_keys();
        let tabs = table.iter().filter(|b| b.keys == "super+Tab").count();
        assert_eq!(tabs, 1, "one key, one binding");
        let tab = table.iter().find(|b| b.keys == "super+Tab").unwrap();
        assert_eq!(tab.action, "shell echo hi");
        // The pairing key is untouched: only what the file names changes.
        assert!(table.iter().any(|b| b.keys == "super+shift+Tab"));
    }

    #[test]
    fn a_default_never_shadows_or_doubles_a_users_key() {
        let mode_key = |keys: &str, action: &str| crate::bindings::RawBinding {
            keys: keys.into(),
            action: action.into(),
            description: None,
            mode: None,
        };
        let c = Config {
            keys: vec![
                // The same combination as the mark default, written otherwise.
                mode_key("alt+super+k", "shell nirux meet-check --notify"),
                // A chord on the first key of a default (Super+Alt+G marks).
                mode_key("super+alt+g t", "terminal"),
                // A user's own single key and chord on one key: both kept,
                // NIRUWM's key resolution then says which is used.
                mode_key("super+alt+y", "browser"),
                mode_key("super+alt+y t", "terminal"),
            ],
            ..Config::default()
        };
        let table = c.effective_keys();
        let on = |spec: &str| {
            let want = crate::bindings::parse_sequence(spec).unwrap();
            table
                .iter()
                .filter(|b| crate::bindings::parse_sequence(&b.keys).ok().as_ref() == Some(&want))
                .map(|b| b.action.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(on("super+alt+k"), vec!["shell nirux meet-check --notify"]);
        assert_eq!(on("super+alt+g"), Vec::<&str>::new());
        assert_eq!(on("super+alt+g t"), vec!["terminal"]);
        assert_eq!(on("super+alt+y"), vec!["browser"]);
        assert_eq!(on("super+alt+y t"), vec!["terminal"]);
        // Every other default is still there.
        assert_eq!(on("super+alt+r"), vec!["mode resize"]);
        assert_eq!(
            table.len(),
            crate::bindings::Action::defaults().len() - 2 + 4
        );
    }

    #[test]
    fn auto_meeting_is_on_by_default_and_configurable() {
        let c = Config::default();
        assert!(c.modes.auto_meeting.enabled);
        assert!(c.modes.auto_meeting.apps.iter().any(|a| a == "teams"));
        assert!(c.modes.auto_meeting.ignore.iter().any(|a| a == "reaper"));
        let c = Config::from_text(
            "[modes.auto_meeting]\nenabled = false\nstart_seconds = 3\nend_seconds = 60\napps = [\"mumble\"]\n\n[modes.focus]\nminutes = 50\n",
        )
        .expect("auto_meeting parses next to a mode");
        assert!(!c.modes.auto_meeting.enabled);
        assert_eq!(c.modes.auto_meeting.apps, vec!["mumble".to_string()]);
        assert_eq!(c.modes.auto_meeting.end_seconds, 60);
        assert!(c.modes.builtin.contains_key("focus"));
        assert!(!c.modes.builtin.contains_key("auto_meeting"));
        assert!(Config::from_text("[modes.auto_meeting]\nend_seconds = 0\n").is_err());
        assert!(Config::from_text("[modes.auto_meeting]\nnonsense = 1\n").is_err());
    }

    #[test]
    fn a_key_in_a_mode_replaces_only_that_modes_key() {
        let mode_key = |keys: &str, action: &str, mode: Option<&str>| crate::bindings::RawBinding {
            keys: keys.into(),
            action: action.into(),
            description: None,
            mode: mode.map(str::to_string),
        };
        let c = Config {
            keys: vec![
                mode_key("h", "resize up", Some("resize")),
                mode_key("super+x t", "terminal", None),
                mode_key("q", "close", Some("windows")),
            ],
            ..Config::default()
        };
        assert!(c.validate().is_ok());
        let table = c.effective_keys();
        let h: Vec<_> = table.iter().filter(|b| b.keys == "h").collect();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].action, "resize up");
        // The resize mode's other keys and the normal keys are untouched.
        assert!(table
            .iter()
            .any(|b| b.keys == "l" && b.mode_name() == "resize"));
        assert!(table
            .iter()
            .any(|b| b.keys == "super+j" && b.mode_name().is_empty()));
        assert!(table
            .iter()
            .any(|b| b.keys == "q" && b.mode_name() == "windows"));
        // A bad mode name or a chord inside a mode is refused.
        for bad in [
            mode_key("h", "close", Some("Big Mode")),
            mode_key("super+x t", "close", Some("resize")),
            mode_key("super+x zz", "close", None),
        ] {
            let c = Config {
                keys: vec![bad],
                ..Config::default()
            };
            assert!(c.validate().is_err());
        }
        // `mode = "default"` is the normal keys.
        let c = Config {
            keys: vec![mode_key("super+Tab", "close", Some("default"))],
            ..Config::default()
        };
        let table = c.effective_keys();
        assert_eq!(table.iter().filter(|b| b.keys == "super+Tab").count(), 1);
    }

    #[test]
    fn display_wake_check_is_on_by_default_and_takes_bools_and_words() {
        assert_eq!(Config::default().idle.display_wake_check, WakeCheck::On);
        let read = |v: &str| {
            toml::from_str::<Config>(&format!("[idle]\ndisplay_wake_check = {v}\n"))
                .map(|c| c.idle.display_wake_check)
        };
        assert_eq!(read("true").unwrap(), WakeCheck::On);
        assert_eq!(read("false").unwrap(), WakeCheck::Off);
        assert_eq!(read("\"off\"").unwrap(), WakeCheck::Off);
        assert_eq!(read("\"MST\"").unwrap(), WakeCheck::Mst);
        assert!(read("\"sometimes\"").is_err(), "a typo is an error");
        assert!(read("3").is_err());
    }

    #[test]
    fn back_and_forth_is_off_unless_the_file_says_so() {
        assert!(!Config::default().monitors.back_and_forth);
        let c: Config = toml::from_str("[monitors]\nback_and_forth = true\n").unwrap();
        assert!(c.monitors.back_and_forth);
    }

    #[test]
    fn adding_an_action_does_not_remove_its_other_shortcuts() {
        let c = Config {
            keys: vec![crate::bindings::RawBinding {
                keys: "super+x".into(),
                action: "focus_next".into(),
                description: None,
                mode: None,
            }],
            ..Config::default()
        };
        let table = c.effective_keys();
        for key in ["super+x", "super+j", "super+Right", "super+Down"] {
            assert!(
                table
                    .iter()
                    .any(|b| b.keys == key && b.action == "focus_next"),
                "missing {key}"
            );
        }
    }

    #[test]
    fn accepts_the_full_bar_section_from_the_example() {
        // Parse the shipped example file: if the bar gains a key here first,
        // this test fails instead of leaving NIRUWM unable to start.
        let example = include_str!("../config.example.toml");
        toml::from_str::<Config>(example).expect("config.example.toml must parse in NIRUWM");
    }

    #[test]
    fn the_example_and_the_defaults_have_the_same_bar_modules() {
        let example: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        let d = Bar::default();
        assert_eq!(example.bar.modules, d.modules);
        assert!(d.modules.iter().any(|m| m == "updates"));
        let disk = d.modules.iter().position(|m| m == "disk").unwrap();
        assert_eq!(d.modules[disk + 1], "drives");
        assert_eq!(d.modules[disk + 2], "share");
        assert_eq!(d.modules[disk + 3], "weather");
        assert!(example.bar.follow_default_modules && d.follow_default_modules);
        assert_eq!((example.bar.disk_warn, d.disk_warn), (90, 90));
        assert_eq!(example.bar.presenting_hide, d.presenting_hide);
    }

    #[test]
    fn presenting_hide_is_accepted_in_the_bar_table() {
        let c: Config =
            toml::from_str("[bar]\npresenting_hide = [\"media\", \"weather\"]\n").unwrap();
        assert_eq!(c.bar.presenting_hide, ["media", "weather"]);
        let d = Bar::default();
        assert!(d.presenting_hide.iter().any(|m| m == "notifications"));
        assert!(!d.presenting_hide.iter().any(|m| m == "clock"));
    }

    #[test]
    fn the_nirubar_0_44_keys_are_accepted_in_the_bar_table() {
        let text = "[bar]\nquiet_hide = [\"weather\", \"media\"]\n\
                    [bar.contextual]\nmedia = false\nheadset = true\n\
                    [bar.history]\nenabled = true\nkeep_hours = 24\n";
        let c = Config::from_text(text).expect("nirubar's keys load");
        assert_eq!(c.bar.quiet_hide, ["weather", "media"]);
        assert!(c.bar.contextual.is_some() && c.bar.history.is_some());
        let d = Config::from_text("").unwrap();
        assert!(d.bar.quiet_hide.is_empty() && d.bar.contextual.is_none());
    }

    #[test]
    fn follow_default_modules_and_disk_warn_parse_and_validate() {
        let c: Config =
            toml::from_str("[bar]\nfollow_default_modules = false\ndisk_warn = 75\n").unwrap();
        assert!(!c.bar.follow_default_modules);
        assert_eq!(c.bar.disk_warn, 75);
        assert!(c.validate().is_ok());
        for bad in [0u8, 100] {
            let mut c = Config::default();
            c.bar.disk_warn = bad;
            assert!(c.validate().is_err(), "disk_warn = {bad} must be refused");
        }
        assert!(toml::from_str::<Config>("[bar]\ndisk_warn = 300\n").is_err());
    }

    #[test]
    fn accepts_every_bar_key() {
        // The bar's own settings must parse here, or `niruwm --check-config`
        // rejects a file the bar just wrote. This drifted once: battery,
        // network and icons were added to NIRUBAR only.
        let shared = r#"
[bar]
enabled = true
title = false
title_max = 60
cell_width = 30
separator = "|"
battery = true
network = true
icons = true
"#;
        let c: Config = toml::from_str(shared).expect("every bar key must parse");
        assert!(c.bar.battery && c.bar.network && c.bar.icons);
    }

    #[test]
    fn bar_position_defaults_top_and_accepts_bottom() {
        let d: Config = toml::from_str("").unwrap();
        assert_eq!(d.bar.position, "top");
        let b: Config = toml::from_str("[bar]\nposition = \"bottom\"\n").unwrap();
        assert_eq!(b.bar.position, "bottom");
    }

    #[test]
    fn per_workspace_ratios_and_master_counts_validate() {
        let c: Config =
            toml::from_str("[monitors]\nmaster_ratios = [0.55, 0.7]\nnmasters = [1, 2]\n").unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.monitors.master_ratios[1], 0.7);
        assert_eq!(c.monitors.nmasters[1], 2);
        let bad: Config = toml::from_str("[monitors]\nmaster_ratios = [0.95]\n").unwrap();
        assert!(bad.validate().is_err());
        let bad: Config = toml::from_str("[monitors]\nnmasters = [0]\n").unwrap();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn accepts_the_bar_config_unchanged() {
        // NIRUBAR and NIRUWM share one file: a key the bar writes must not
        // stop the window manager from starting.
        let shared = r#"
theme = "niru-noir"
terminal = ["kitty"]

[bar]
title = true
cell_width = 34
"#;
        let c: Config = toml::from_str(shared).expect("shared config must parse");
        assert!(c.bar.show_title);
        assert_eq!(c.bar.cell_width, 34);
        assert_eq!(c.terminal, vec!["kitty"]);
    }

    #[test]
    fn nightlight_schedule_and_brightness_validate() {
        let c: Config = toml::from_str(
            "[nightlight]\nmode = \"fixed\"\non = \"20:30\"\noff = \"07:15\"\n[brightness]\nstep = 7\ndevice = \"intel_backlight\"\n",
        )
        .unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.brightness.step, 7);
        assert!(c.brightness.dim_below_floor, "on by default");
        let off: Config = toml::from_str("[brightness]\ndim_below_floor = false\n").unwrap();
        assert!(!off.brightness.dim_below_floor);
        assert_eq!(c.nightlight.mode, "fixed");
        let bad: Config = toml::from_str("[nightlight]\nmode = \"sometimes\"\n").unwrap();
        assert!(bad.validate().is_err());
        let bad: Config = toml::from_str("[brightness]\nstep = 0\n").unwrap();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn reopen_is_on_by_default_and_can_be_turned_off() {
        let c: Config = toml::from_str("").unwrap();
        assert!(c.reopen.enabled);
        let c: Config = toml::from_str("[reopen]\nenabled = false\n").unwrap();
        assert!(!c.reopen.enabled);
        assert!(toml::from_str::<Config>("[reopen]\nenabeld = false\n").is_err());
    }

    #[test]
    fn pip_and_smart_gaps_have_defaults_and_validate() {
        let c = Config::default();
        assert!(c.smart_gaps);
        assert_eq!(c.pip, PipConfig::default());
        assert_eq!(
            (c.pip.size, c.pip.corner.as_str(), c.pip.auto),
            (25, "bottom-right", true)
        );
        let c: Config = toml::from_str(
            "smart_gaps = false\n[pip]\nsize = 30\ncorner = \"top-left\"\nauto = false\n",
        )
        .unwrap();
        assert!(!c.smart_gaps);
        assert!(c.validate().is_ok());
        let bad: Config = toml::from_str("[pip]\nsize = 80\n").unwrap();
        assert!(bad.validate().is_err());
        let bad: Config = toml::from_str("[pip]\ncorner = \"middle\"\n").unwrap();
        assert!(bad.validate().is_err());
        assert!(toml::from_str::<Config>("[pip]\nsise = 30\n").is_err());
    }

    #[test]
    fn gradual_nightlight_is_the_default_and_validates() {
        let c = Config::default();
        assert_eq!(c.nightlight.mode, "gradual");
        assert_eq!(c.nightlight.start_temperature, 5500);
        assert_eq!(c.nightlight.temperature, 3500);
        assert_eq!(c.nightlight.not_before, "19:00");
        assert_eq!(c.nightlight.deepest_at, "22:00");
        let c: Config = toml::from_str(
            "[nightlight]\nmode = \"gradual\"\nstart_temperature = 5000\nnot_before = \"18:30\"\ndeepest_at = \"00:30\"\n",
        )
        .unwrap();
        assert!(c.validate().is_ok());
        for bad in [
            "[nightlight]\nstart_temperature = 999\n",
            "[nightlight]\nstart_temperature = 10001\n",
            "[nightlight]\nnot_before = \"7pm\"\n",
            "[nightlight]\ndeepest_at = \"24:00\"\n",
        ] {
            let c: Config = toml::from_str(bad).unwrap();
            assert!(c.validate().is_err(), "{bad} must be refused");
        }
        // The shipped example uses the default mode.
        let example = Config::from_text(include_str!("../config.example.toml")).unwrap();
        assert_eq!(example.nightlight.mode, "gradual");
    }

    #[test]
    fn partial_config_falls_back_to_defaults() {
        let c: Config = toml::from_str("[bar]\ntitle = true\n").unwrap();
        assert!(c.bar.show_title);
        assert_eq!(c.bar.cell_width, 30);
        assert_eq!(c.gap, 8);
    }

    #[test]
    fn all_builtin_themes_load() {
        for name in Theme::builtin() {
            let t = Theme::load(name).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!t.name.is_empty());
        }
    }

    #[test]
    fn themes_differ_in_background() {
        let mut seen = std::collections::HashSet::new();
        for name in Theme::builtin() {
            let t = Theme::load(name).unwrap();
            assert!(
                seen.insert(t.background.clone()),
                "{name} reuses another theme's background"
            );
        }
    }

    #[test]
    fn reject_bad_theme_name() {
        assert!(Theme::load("../bad").is_err());
    }

    #[test]
    fn reject_bad_cell_width() {
        let mut c = Config::default();
        c.bar.cell_width = 4;
        assert!(c.validate().is_err());
    }

    #[test]
    fn invalid_clock_formats_are_rejected_like_nirubar() {
        for bad in ["%", "%Q", "%#", "%#z", ""] {
            let mut c = Config::default();
            c.bar.time_format = bad.into();
            assert!(c.validate().is_err(), "accepted time format {bad:?}");
            c.bar.time_format = "%H:%M".into();
            c.bar.date_format = bad.into();
            assert!(c.validate().is_err(), "accepted date format {bad:?}");
        }
    }

    #[test]
    fn idle_times_parse_and_use_documented_names() {
        let c: Config =
            toml::from_str("[idle]\nscreensaver_timeout = 5\nlock_after_screensaver = 2\n")
                .expect("[idle] must parse");
        assert_eq!(c.idle.screensaver_timeout, 5);
        assert_eq!(c.idle.lock_after_screensaver, 2);
        assert!(
            c.idle.lock_on_lid_close,
            "locking on a docked lid close is on by default"
        );
        assert!(c.validate().is_ok());
    }

    #[test]
    fn idle_defaults_apply_when_the_section_is_missing() {
        let c: Config = toml::from_str("theme = \"niru-noir\"\n").unwrap();
        assert_eq!(c.idle.screensaver_timeout, 15);
        assert_eq!(c.idle.lock_after_screensaver, 5);
        assert_eq!(c.idle.dpms_off_after_lock, 5);
        assert_eq!(c.idle.ac_minutes(), [15, 5, 5]);
        assert_eq!(c.idle.battery_minutes(), [15, 2, 2]);
        assert!(c.validate().is_ok(), "an absent [idle] must stay valid");
    }

    #[test]
    fn battery_timers_parse_and_never_lengthen_a_shorter_ac_choice() {
        let c: Config = toml::from_str(
            "[idle]\nscreensaver_timeout = 10\nlock_after_screensaver_battery = 1\n\
             dpms_off_after_lock_battery = 3\nscreensaver_timeout_battery = 8\n",
        )
        .unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.idle.battery_minutes(), [8, 1, 3]);
        assert_eq!(c.idle.ac_minutes(), [10, 5, 5]);
        // Unset battery keys: the shorter of the default and the AC value.
        let c: Config = toml::from_str(
            "[idle]\nscreensaver_timeout = 10\nlock_after_screensaver = 1\ndpms_off_after_lock = 0\n",
        )
        .unwrap();
        assert_eq!(
            c.idle.battery_minutes(),
            [10, 1, 0],
            "0 keeps the display on"
        );
        let c: Config = toml::from_str("[idle]\nlock_after_screensaver = 30\n").unwrap();
        assert_eq!(c.idle.battery_minutes(), [15, 2, 2]);
        // Out of range.
        for bad in [
            "screensaver_timeout_battery = 0",
            "screensaver_timeout_battery = 1441",
            "lock_after_screensaver_battery = 1441",
            "dpms_off_after_lock_battery = 1441",
            "dpms_off_after_lock = 1441",
        ] {
            let c: Config = toml::from_str(&format!("[idle]\n{bad}\n")).unwrap();
            assert!(c.validate().is_err(), "accepted {bad}");
        }
        let wild = IdleConfig {
            screensaver_timeout_battery: Some(0),
            lock_after_screensaver_battery: Some(99_999),
            ..IdleConfig::default()
        }
        .safe();
        assert_eq!(wild.battery_minutes(), [15, IdleConfig::MAX_MINUTES, 2]);
    }

    #[test]
    fn old_idle_spellings_are_still_accepted() {
        let c: Config =
            toml::from_str("[idle]\nidle_minutes = 7\nlock_after_minutes = 3\n").unwrap();
        assert_eq!(c.idle.screensaver_timeout, 7);
        assert_eq!(c.idle.lock_after_screensaver, 3);
    }

    #[test]
    fn a_zero_screensaver_timeout_is_rejected_not_silently_unlocked() {
        let mut c = Config::default();
        c.idle.screensaver_timeout = 0;
        assert!(c.validate().is_err(), "zero must not mean 'never'");
    }

    #[test]
    fn absurd_idle_values_are_rejected_or_clamped() {
        let mut c = Config::default();
        c.idle.screensaver_timeout = IdleConfig::MAX_MINUTES + 1;
        assert!(c.validate().is_err());

        // The runtime clamp never produces a zero or an out-of-range timer.
        let already = IdleConfig {
            screensaver_timeout: 0,
            lock_after_screensaver: 99_999,
            dpms_off_after_lock: 0,
            screensaver_timeout_battery: None,
            lock_after_screensaver_battery: None,
            dpms_off_after_lock_battery: None,
            lock_on_lid_close: false,
            honor_app_inhibit: false,
            proximity_device: "aa:bb:cc:dd:ee:ff".into(),
            proximity_lock_after: 5,
            display_wake_check: WakeCheck::Mst,
        };
        let safe = already.safe();
        assert_eq!(safe.display_wake_check, WakeCheck::Mst, "kept as set");
        assert_eq!(safe.proximity_device, "AA:BB:CC:DD:EE:FF");
        assert_eq!(safe.proximity_lock_after, 10, "too short is clamped");
        let mut bad = Config::default();
        bad.idle.proximity_device = "my phone".into();
        assert!(bad.validate().is_err(), "a name is not an address");
        bad.idle.proximity_device = "AA:BB:CC:DD:EE:FF".into();
        assert!(bad.validate().is_ok());
        bad.idle.proximity_lock_after = 601;
        assert!(bad.validate().is_err());
        assert_eq!(safe.screensaver_timeout, 15, "bad timeout falls back");
        assert_eq!(safe.lock_after_screensaver, IdleConfig::MAX_MINUTES);
        assert_eq!(safe.dpms_off_after_lock, 0, "0 keeps the display on");
        assert!(!safe.lock_on_lid_close, "an explicit false is kept");
        assert!(!safe.honor_app_inhibit, "an explicit false is kept");
    }

    #[test]
    fn the_power_profile_follows_the_source_by_default() {
        let h: Config = toml::from_str("[battery]\nhibernate_after_minutes = 180\n").unwrap();
        assert_eq!(h.battery.hibernate_after_minutes, 180);
        assert!(h.validate().is_ok());
        let too_long: Config =
            toml::from_str("[battery]\nhibernate_after_minutes = 20000\n").unwrap();
        assert!(too_long.validate().is_err());
        assert_eq!(Config::default().battery.hibernate_after_minutes, 120);
        assert!(Config::default().battery.frugal_compositor);
        let keep: Config = toml::from_str("[battery]\nfrugal_compositor = false\n").unwrap();
        assert!(!keep.battery.frugal_compositor && keep.battery.frugal);
        let c: Config = toml::from_str("[battery]\ncharge_limit = 80\n").unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.battery.profile_for("battery", true), Some("power-saver"));
        assert_eq!(c.battery.profile_for("battery", false), Some("balanced"));
        assert_eq!(c.battery.profile_for("ac", false), Some("balanced"));
        assert_eq!(c.battery.profile_for("unknown", true), None);
        let c: Config = toml::from_str(
            "[battery]\nauto_profile = true\nprofile_on_battery = \"keep\"\nprofile_on_ac = \"performance\"\n",
        )
        .unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.battery.profile_for("battery", true), None);
        assert_eq!(c.battery.profile_for("battery", false), None);
        assert_eq!(c.battery.profile_for("ac", false), Some("performance"));
        let c: Config = toml::from_str("[battery]\nauto_profile = false\n").unwrap();
        assert_eq!(c.battery.profile_for("battery", true), None);
        let c: Config = toml::from_str("[battery]\nprofile_on_ac = \"turbo\"\n").unwrap();
        assert!(c.validate().is_err());
        let c: Config = toml::from_str("[battery]\nprofile_on_battery = \"\"\n").unwrap();
        assert!(c.validate().is_ok());
    }

    #[test]
    fn power_saver_waits_for_a_low_battery() {
        let c = BatteryConfig::default();
        assert_eq!(c.power_saver_below_percent, 30);
        // Coming off AC at 79 %: balanced, not the 2 GHz power-saver.
        assert!(!c.battery_low(Some(79), None));
        assert!(!c.battery_low(Some(30), Some(false)));
        assert!(c.battery_low(Some(29), Some(false)));
        // Hysteresis: low until 35 %.
        assert!(c.battery_low(Some(31), Some(true)));
        assert!(c.battery_low(Some(34), Some(true)));
        assert!(!c.battery_low(Some(35), Some(true)));
        // Unknown charge: low, as before 0.53.
        assert!(c.battery_low(None, None));
        assert!(c.battery_low(None, Some(false)));
        // 0 never, 100 always (the pre-0.53 behaviour).
        let never = BatteryConfig {
            power_saver_below_percent: 0,
            ..Default::default()
        };
        assert!(!never.battery_low(Some(1), Some(false)));
        assert!(!never.battery_low(None, None));
        let always = BatteryConfig {
            power_saver_below_percent: 100,
            ..Default::default()
        };
        assert!(always.battery_low(Some(99), None));
        assert!(always.battery_low(Some(100), Some(false)));
        // Another battery profile ignores the charge.
        let b = BatteryConfig {
            profile_on_battery: "performance".into(),
            ..Default::default()
        };
        assert_eq!(b.profile_for("battery", false), Some("performance"));
        assert_eq!(b.profile_for("battery", true), Some("performance"));
        let bad: Config = toml::from_str("[battery]\npower_saver_below_percent = 101\n").unwrap();
        assert!(bad.validate().is_err());
        let ok: Config = toml::from_str("[battery]\npower_saver_below_percent = 15\n").unwrap();
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn programs_may_pause_the_idle_ladder_unless_turned_off() {
        let c: Config = toml::from_str("[idle]\nscreensaver_timeout = 5\n").unwrap();
        assert!(c.idle.honor_app_inhibit, "on by default");
        let c: Config = toml::from_str("[idle]\nhonor_app_inhibit = false\n").unwrap();
        assert!(!c.idle.honor_app_inhibit);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn idle_section_is_accepted_by_the_full_shared_file() {
        // NIRUWM must accept the section even though NIRUIDLE owns it.
        let mut c = Config::default();
        c.idle.screensaver_timeout = 3;
        assert!(c.validate().is_ok());
    }
}
