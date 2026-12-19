//! Desktop modes (NIRUWM 0.43, per-computer baselines since 0.47): one
//! engine for default, meeting, focus, strict focus, studio, evening,
//! present, game and the custom modes of `[[modes.custom]]`.
//!
//! NIRUWM owns the choice. `niructl mode set NAME [--minutes N]` asks it
//! (through `niructl do desktop_mode ...`); the manager keeps one manual
//! choice with an optional end time in the root property
//! `_NIRUWM_DESKTOP_MODE`, so a restart in place or a crash keeps it, and
//! in `~/.local/state/niruwm/desktop-mode`, so a reboot keeps it too (a
//! timed mode whose time ran out meanwhile is dropped).
//!
//! Every switch starts from this computer's baseline, never from the mode
//! before: the baseline (`~/.config/niruwm/mode-baseline.toml`, captured
//! the first time a mode is chosen) holds this machine's own brightness,
//! night light, volume, microphone, power profile and Do Not Disturb, and a
//! mode is the baseline with its definition on top. Meeting then evening is
//! the same as default then evening. Going to default applies the baseline.
//!
//! Studio and present keep the code they had: `niructl studio` and
//! `niructl present` still change DND, the power profile, the compositor
//! and the bar, and remember what to put back. Choosing studio or present
//! runs them; turning them on or off directly is seen through their root
//! properties and becomes the manual choice (or ends it), so the engine and
//! the old commands never disagree. Studio turned on by a DAW window
//! (`[studio] auto_enable`) is an automatic layer above the manual choice.
//!
//! The effects are applied by `niructl mode apply`, which the manager starts
//! after every change. While studio is on it holds DND and the power
//! profile, presenting holds DND: those keys are left to them and applied
//! when they let go. `_NIRUWM_MODE_SAVED` records which mode was applied
//! last and what was held. Priority: automatic studio first, then the
//! manual choice, then automatic presenting (NIRUPRES).

use crate::config::{ModeDef, ModesConfig, NightLightSetting, BUILTIN_MODES, DEFAULT_ALIASES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Root property: the manual choice, `name=focus\nuntil=1700000000\n`.
pub const STATE: &str = "_NIRUWM_DESKTOP_MODE";
/// Root property: which mode `niructl mode apply` applied last and which
/// keys other layers held then.
pub const SAVED: &str = "_NIRUWM_MODE_SAVED";
/// The value of `_NIRU_IDLE_INHIBIT` while a mode keeps the screen awake.
pub const IDLE_HOLDER: &str = "mode";
/// The name of the default mode.
pub const DEFAULT: &str = "default";

/// One built-in mode's words.
pub struct ModeInfo {
    pub name: &'static str,
    pub label: &'static str,
    /// The old glyph: one Font Awesome 4 glyph (every Nerd Font has it), for
    /// a computer without Nirufont.
    pub icon: &'static str,
    /// The Nirufont icon name; Solid at + 0x8000 for the active mode.
    pub nirufont: &'static str,
    pub description: &'static str,
    /// Whether a time limit makes sense (`--minutes`).
    pub takes_minutes: bool,
}

pub const MODES: &[ModeInfo] = &[
    ModeInfo {
        name: "default",
        label: "Default",
        icon: "\u{f017}", // fa-clock-o
        nirufont: "mode-normal",
        description: "This computer's own normal settings",
        takes_minutes: false,
    },
    ModeInfo {
        name: "meeting",
        label: "Meeting",
        icon: "\u{f0c0}", // fa-users
        nirufont: "mode-meeting",
        description: "Only calls and reminders pop up, microphone on, balanced power, screen kept awake, microphone and camera check",
        takes_minutes: true,
    },
    ModeInfo {
        name: "focus",
        label: "Focus",
        icon: "\u{f05b}", // fa-crosshairs
        nirufont: "mode-focus",
        description: "Do Not Disturb, a little dimmer, a quiet bar",
        takes_minutes: true,
    },
    ModeInfo {
        name: "strict",
        label: "Strict focus",
        icon: "\u{f070}", // fa-eye-slash
        nirufont: "eye-off",
        description: "Everything held, only the clock on the bar. Super+Ctrl+Escape ends it",
        takes_minutes: true,
    },
    ModeInfo {
        name: "studio",
        label: "Studio",
        icon: "\u{f025}", // fa-headphones
        nirufont: "mode-studio",
        description: "Studio: no screen saver, lock or popups; compositor off; performance; PipeWire buffer. On by itself while a DAW is open",
        takes_minutes: false,
    },
    ModeInfo {
        name: "evening",
        label: "Evening",
        icon: "\u{f186}", // fa-moon-o
        nirufont: "night-light",
        description: "Warm night light, screen at 40 %, a little quieter",
        takes_minutes: true,
    },
    ModeInfo {
        name: "present",
        label: "Present",
        icon: "\u{f108}", // fa-desktop
        nirufont: "mode-present",
        description: "Presenting: Do Not Disturb, private bar modules hidden, screen kept awake",
        takes_minutes: true,
    },
    ModeInfo {
        name: "game",
        label: "Game",
        icon: "\u{f11b}", // fa-gamepad
        nirufont: "mode-game",
        description: "Performance power profile, Do Not Disturb, screen kept awake",
        takes_minutes: true,
    },
];

/// The glyph of a custom mode without Nirufont: fa-circle-o.
const CUSTOM_GLYPH: &str = "\u{f10c}";

/// A built-in mode's definition (before `[modes.NAME]`).
pub fn builtin_def(name: &str) -> ModeDef {
    let s = |v: &str| Some(v.to_string());
    match name {
        "meeting" => ModeDef {
            dnd: s("meeting"),
            mic: s("unmute"),
            power_profile: s("balanced"),
            idle_inhibit: Some(true),
            ..ModeDef::default()
        },
        "focus" => ModeDef {
            dnd: s("on"),
            brightness_delta: Some(-15),
            bar: s("quiet"),
            ..ModeDef::default()
        },
        "strict" => ModeDef {
            dnd: s("hold"),
            bar: s("strict"),
            ..ModeDef::default()
        },
        "studio" => ModeDef {
            studio: Some(true),
            dnd: s("on"),
            power_profile: s("performance"),
            ..ModeDef::default()
        },
        "evening" => ModeDef {
            night_light: Some(NightLightSetting::Kelvin(2700)),
            brightness: Some(40),
            volume_delta: Some(-10),
            ..ModeDef::default()
        },
        "present" => ModeDef {
            idle_inhibit: Some(true),
            ..ModeDef::default()
        },
        "game" => ModeDef {
            dnd: s("on"),
            power_profile: s("performance"),
            idle_inhibit: Some(true),
            ..ModeDef::default()
        },
        _ => ModeDef::default(),
    }
}

/// One mode as every mode UI shows it (`niructl mode list --json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mode {
    pub name: String,
    pub label: String,
    /// The Font Awesome 4 fallback glyph.
    pub icon: String,
    /// The Nirufont icon name.
    pub nirufont: String,
    pub description: String,
    pub takes_minutes: bool,
    pub custom: bool,
    /// The definition with `[modes.NAME]` applied.
    pub def: ModeDef,
}

impl Mode {
    /// `full`, `quiet` or `strict`.
    pub fn bar(&self) -> &str {
        self.def.bar.as_deref().unwrap_or("full")
    }

    /// The Nirufont glyph (Outline).
    pub fn nirufont_char(&self) -> char {
        nirufont_icons::by_name(&self.nirufont)
            .or_else(|| nirufont_icons::by_name("mode-normal"))
            .unwrap_or(' ')
    }
}

/// Every mode in menu order: the built-in ones as `[modes.NAME]` changes
/// them, then the custom ones.
pub fn catalog(cfg: &ModesConfig) -> Vec<Mode> {
    let mut out: Vec<Mode> = MODES
        .iter()
        .map(|m| {
            let over = cfg.builtin.get(m.name).cloned().unwrap_or_default();
            let def = builtin_def(m.name).merged(&over);
            Mode {
                name: m.name.into(),
                label: def.label.clone().unwrap_or_else(|| m.label.into()),
                icon: m.icon.into(),
                nirufont: def.icon.clone().unwrap_or_else(|| m.nirufont.into()),
                description: def
                    .description
                    .clone()
                    .unwrap_or_else(|| m.description.into()),
                takes_minutes: m.takes_minutes,
                custom: false,
                def,
            }
        })
        .collect();
    for c in &cfg.custom {
        let Some(name) = c.name.clone() else { continue };
        if out.iter().any(|m| m.name == name) {
            continue;
        }
        let label = c.label.clone().unwrap_or_else(|| {
            let mut chars = name.chars();
            chars
                .next()
                .map(|f| f.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
                .replace('-', " ")
        });
        out.push(Mode {
            label,
            icon: CUSTOM_GLYPH.into(),
            nirufont: c.icon.clone().unwrap_or_else(|| "mode-normal".into()),
            description: c
                .description
                .clone()
                .unwrap_or_else(|| "A mode of your own".into()),
            takes_minutes: true,
            custom: true,
            def: c.clone(),
            name,
        });
    }
    out
}

/// The mode's own name for NAME: the aliases of default become `default`.
pub fn canonical(name: &str) -> &str {
    if DEFAULT_ALIASES.contains(&name) {
        DEFAULT
    } else {
        name
    }
}

/// NAME (or an alias) in the catalogue.
pub fn find<'a>(modes: &'a [Mode], name: &str) -> Option<&'a Mode> {
    let name = canonical(name);
    modes.iter().find(|m| m.name == name)
}

/// The names, in menu order.
pub fn names(modes: &[Mode]) -> Vec<String> {
    modes.iter().map(|m| m.name.clone()).collect()
}

/// Whether NAME could be a mode at all (the window manager checks the
/// catalogue when it is asked).
#[allow(dead_code)] // the key binding parser uses it
pub fn plausible(name: &str) -> bool {
    BUILTIN_MODES.contains(&name)
        || DEFAULT_ALIASES.contains(&name)
        || crate::config::valid_mode_name(name)
}

/// The manual choice as `_NIRUWM_DESKTOP_MODE` holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manual {
    pub name: String,
    /// Unix seconds when it ends by itself.
    pub until: Option<u64>,
    pub since: u64,
    /// Turned on by its own command (`niructl studio on`, `present on`),
    /// not chosen as a mode: that command undoes what it did, and nothing
    /// of the baseline is applied when it comes or goes.
    pub by_hand: bool,
    /// Meeting mode turned on by a call (`[modes.auto_meeting]`): it gives
    /// way to the choice before it when the call ends, unless the user
    /// chose something else meanwhile.
    pub auto: bool,
}

impl Manual {
    pub fn format(&self) -> String {
        let mut out = format!("version=1\nname={}\nsince={}\n", self.name, self.since);
        if let Some(u) = self.until {
            out.push_str(&format!("until={u}\n"));
        }
        if self.by_hand {
            out.push_str("via=command\n");
        } else if self.auto {
            out.push_str("via=call\n");
        }
        out
    }

    /// `None` for an empty or foreign value, or the default mode.
    pub fn parse(text: &str) -> Option<Self> {
        let mut m = Manual::default();
        let mut version = false;
        for line in text.lines() {
            match line.split_once('=') {
                Some(("version", v)) => version = v == "1",
                Some(("name", v)) => m.name = v.trim().to_string(),
                Some(("until", v)) => m.until = v.trim().parse().ok(),
                Some(("since", v)) => m.since = v.trim().parse().unwrap_or(0),
                Some(("via", v)) => {
                    m.by_hand = v.trim() == "command";
                    m.auto = v.trim() == "call";
                }
                _ => {}
            }
        }
        (version && plausible(&m.name) && canonical(&m.name) != DEFAULT).then_some(m)
    }

    /// Whether its time ran out at NOW (unix seconds).
    pub fn expired(&self, now: u64) -> bool {
        self.until.is_some_and(|u| u <= now)
    }
}

/// The file that keeps the manual choice across a reboot.
#[allow(dead_code)] // the window manager writes it, niructl reads it
pub fn state_file() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/state")
        });
    base.join("niruwm/desktop-mode")
}

/// The layers in effect: the automatic ones and the manual choice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layers {
    pub manual: Option<String>,
    /// The manual choice is meeting turned on by a call.
    pub manual_auto: bool,
    pub studio_on: bool,
    /// Studio was turned on by a DAW window.
    pub studio_auto: bool,
    /// The DAW that did, for the source (`auto:reaper`).
    pub studio_reason: String,
    pub presenting: bool,
    /// Presenting watches a process (NIRUPRES).
    pub present_auto: bool,
}

/// The mode that counts, and why: `(active, source)`.
pub fn resolve(l: &Layers) -> (String, String) {
    let reason = if l.studio_reason.is_empty() {
        "daw"
    } else {
        l.studio_reason.as_str()
    };
    if l.studio_on && l.studio_auto {
        return ("studio".into(), format!("auto:{reason}"));
    }
    if let Some(m) = &l.manual {
        let source = if l.manual_auto { "auto:call" } else { "manual" };
        return (m.clone(), source.into());
    }
    if l.studio_on {
        return ("studio".into(), "manual".into());
    }
    if l.presenting {
        let source = if l.present_auto {
            "auto:nirupres"
        } else {
            "manual"
        };
        return ("present".into(), source.into());
    }
    (DEFAULT.into(), "manual".into())
}

/// Every mode in effect, the one that counts first.
pub fn active_layers(l: &Layers) -> Vec<String> {
    let mut out = vec![resolve(l).0];
    let mut add = |name: &str, on: bool| {
        if on && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    };
    add("studio", l.studio_on);
    if let Some(m) = &l.manual {
        add(m, true);
    }
    add("present", l.presenting);
    if out.len() > 1 {
        out.retain(|n| n != DEFAULT);
    }
    out
}

/// This computer's own settings, which every mode starts from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Baseline {
    /// Percent per display (`eDP-1`, `DP-1` ...).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub brightness: BTreeMap<String, u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub night_light: Option<NightLightState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mic_level: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mic_muted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_profile: Option<String>,
    /// `off`, `on`, `meeting` or `hold`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dnd: Option<String>,
}

/// The night light in the baseline.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NightLightState {
    pub on: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kelvin: Option<u32>,
    /// The night light follows its schedule (`[nightlight] mode` is not
    /// manual): the baseline is the schedule, not the value at capture.
    pub schedule: bool,
}

impl Baseline {
    pub fn path() -> std::path::PathBuf {
        crate::config::directory().join("mode-baseline.toml")
    }

    pub fn to_text(&self) -> String {
        let body = toml::to_string(self).unwrap_or_default();
        format!(
            "# This computer's own settings: every desktop mode starts from them\n\
             # and the default mode puts them back. `niructl mode baseline save`\n\
             # replaces them with the current state, `reset` forgets them.\n{body}"
        )
    }

    pub fn from_text(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    pub fn load() -> Option<Self> {
        let text = std::fs::read_to_string(Self::path()).ok()?;
        match Self::from_text(&text) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("niructl: mode-baseline.toml: {e}; capturing a new one");
                None
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("toml.new");
        std::fs::write(&temp, self.to_text())?;
        std::fs::rename(temp, path)
    }
}

/// The night light a mode asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NightTarget {
    Off,
    /// On at this temperature, or the schedule's "on" value.
    On(Option<u32>),
    /// Whatever the night-light schedule says now.
    Schedule,
}

/// What a mode makes the computer look like: the baseline with the mode's
/// definition on top. `None` leaves a thing alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub brightness: BTreeMap<String, u32>,
    pub night_light: Option<NightTarget>,
    pub volume: Option<u32>,
    pub mic_muted: Option<bool>,
    pub mic_level: Option<u32>,
    /// The profile, and whether the mode chose it (else it is the baseline
    /// and the battery settings may pick another one).
    pub power: Option<(String, bool)>,
    pub dnd: Option<String>,
}

fn shift(base: u32, delta: i32, floor: u32) -> u32 {
    (i64::from(base) + i64::from(delta)).clamp(i64::from(floor), 100) as u32
}

/// The mode DEF on top of BASELINE.
pub fn target(baseline: &Baseline, def: &ModeDef) -> Target {
    let brightness = baseline
        .brightness
        .iter()
        .map(|(display, base)| {
            let v = match (def.brightness, def.brightness_delta) {
                (Some(abs), _) => abs.min(100),
                // A delta never turns a screen black.
                (None, Some(d)) => shift(*base, d, 5.min(*base)),
                _ => *base,
            };
            (display.clone(), v)
        })
        .collect();
    let night_light = match &def.night_light {
        Some(NightLightSetting::Kelvin(k)) => Some(NightTarget::On(Some(*k))),
        Some(NightLightSetting::Word(w)) if w == "on" => Some(NightTarget::On(None)),
        Some(NightLightSetting::Word(_)) => Some(NightTarget::Off),
        None => baseline.night_light.as_ref().map(|n| {
            if n.schedule {
                NightTarget::Schedule
            } else if n.on {
                NightTarget::On(n.kelvin)
            } else {
                NightTarget::Off
            }
        }),
    };
    let volume = match (def.volume, def.volume_delta, baseline.volume) {
        (Some(v), _, _) => Some(v),
        (None, Some(d), Some(base)) => Some(shift(base, d, 0)),
        (_, _, base) => base,
    };
    Target {
        brightness,
        night_light,
        volume,
        mic_muted: def
            .mic
            .as_deref()
            .map(|m| m == "mute")
            .or(baseline.mic_muted),
        mic_level: def.mic_level.or(baseline.mic_level),
        power: def
            .power_profile
            .clone()
            .map(|p| (p, true))
            .or_else(|| baseline.power_profile.clone().map(|p| (p, false))),
        dnd: def.dnd.clone().or_else(|| baseline.dnd.clone()),
    }
}

/// A key another layer can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Dnd,
    Power,
}

impl Held {
    fn word(self) -> &'static str {
        match self {
            Held::Dnd => "dnd",
            Held::Power => "power",
        }
    }
}

/// What studio and presenting hold while they are on.
pub fn held_by_layers(studio_on: bool, presenting: bool) -> Vec<Held> {
    let mut out = Vec::new();
    if studio_on || presenting {
        out.push(Held::Dnd);
    }
    if studio_on {
        out.push(Held::Power);
    }
    out
}

/// `_NIRUWM_MODE_SAVED`: the mode applied last and the keys that were held
/// by another layer then (applied when it lets go).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// `None`: nothing applied yet in this X session (or the record is
    /// from NIRUWM before 0.47).
    pub applied: Option<String>,
    pub held: Vec<Held>,
    /// A record of NIRUWM 0.43 to 0.46: what it had changed.
    pub legacy: Option<Owned>,
    /// The mode applied last was turned on by its own command.
    pub by_hand: bool,
    /// Do Not Disturb as it was when a call turned meeting mode on: put
    /// back when the call ends (`niructl mode apply --after-call`).
    pub dnd_before: Option<String>,
}

impl Record {
    pub fn format(&self) -> String {
        let held: Vec<&str> = self.held.iter().map(|h| h.word()).collect();
        let mut out = format!(
            "version=2\napplied={}\nheld={}\nhand={}\n",
            self.applied.as_deref().unwrap_or(""),
            held.join(","),
            u8::from(self.by_hand)
        );
        if let Some(d) = &self.dnd_before {
            out.push_str(&format!("dnd_before={d}\n"));
        }
        out
    }

    pub fn parse(text: &str) -> Self {
        let mut r = Record::default();
        let mut version = "";
        for line in text.lines() {
            match line.split_once('=') {
                Some(("version", v)) => version = v,
                Some(("applied", v)) if !v.is_empty() => r.applied = Some(v.to_string()),
                Some(("hand", v)) => r.by_hand = v == "1",
                Some(("dnd_before", v)) if !v.is_empty() => r.dnd_before = Some(v.to_string()),
                Some(("held", v)) => {
                    r.held = v
                        .split(',')
                        .filter_map(|w| match w {
                            "dnd" => Some(Held::Dnd),
                            "power" => Some(Held::Power),
                            _ => None,
                        })
                        .collect()
                }
                _ => {}
            }
        }
        if version == "1" {
            return Record {
                legacy: Some(Owned::parse(text)),
                ..Record::default()
            };
        }
        r
    }
}

/// What NIRUWM 0.43 to 0.46 changed (`_NIRUWM_MODE_SAVED` version 1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owned {
    /// DND was off and the mode turned it on.
    pub dnd: bool,
    /// `(previous, set)` power profiles.
    pub power: Option<(String, String)>,
}

impl Owned {
    pub fn parse(text: &str) -> Self {
        let mut o = Owned::default();
        let (mut prev, mut set) = (None, None);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("dnd", v)) => o.dnd = v == "1",
                Some(("power_prev", v)) => prev = Some(v.to_string()),
                Some(("power_set", v)) => set = Some(v.to_string()),
                _ => {}
            }
        }
        if let (Some(a), Some(b)) = (prev, set) {
            if !a.is_empty() && !b.is_empty() {
                o.power = Some((a, b));
            }
        }
        o
    }

    /// A baseline captured under an old mode: what was there before it.
    pub fn correct(&self, b: &mut Baseline) {
        if self.dnd && b.dnd.is_some() {
            b.dnd = Some("off".into());
        }
        if let Some((prev, _)) = &self.power {
            if b.power_profile.as_deref().is_some_and(|p| p != AUTO_POWER) {
                b.power_profile = Some(prev.clone());
            }
        }
    }
}

/// The part of TARGET to apply now, and the record afterwards. A new mode
/// applies everything other layers do not hold; the same mode again only
/// applies what was held before and is free now.
pub fn plan(
    record: &Record,
    applied: &str,
    target: &Target,
    held_now: &[Held],
) -> (Target, Record) {
    let wanted = |h: Held| match h {
        Held::Dnd => target.dnd.is_some(),
        Held::Power => target.power.is_some(),
    };
    let changed = record.applied.as_deref() != Some(applied);
    let (mut out, held): (Target, Vec<Held>) = if changed {
        let held = held_now.iter().copied().filter(|h| wanted(*h)).collect();
        (target.clone(), held)
    } else {
        let freed: Vec<Held> = record
            .held
            .iter()
            .copied()
            .filter(|h| !held_now.contains(h))
            .collect();
        let mut t = Target::default();
        if freed.contains(&Held::Dnd) {
            t.dnd = target.dnd.clone();
        }
        if freed.contains(&Held::Power) {
            t.power = target.power.clone();
        }
        let held = record
            .held
            .iter()
            .copied()
            .filter(|h| held_now.contains(h))
            .collect();
        (t, held)
    };
    for h in held_now {
        match h {
            Held::Dnd => out.dnd = None,
            Held::Power => out.power = None,
        }
    }
    (
        out,
        Record {
            applied: Some(applied.to_string()),
            held,
            ..Record::default()
        },
    )
}

/// The part of TARGET a call's meeting changes: the keys the meeting
/// definition sets, never the microphone (a call app has its own mute, and
/// a call must not unmute a microphone the user muted).
pub fn call_keys(target: &Target, meeting: &ModeDef) -> Target {
    Target {
        brightness: if meeting.brightness.is_some() || meeting.brightness_delta.is_some() {
            target.brightness.clone()
        } else {
            BTreeMap::new()
        },
        night_light: meeting.night_light.as_ref().and(target.night_light.clone()),
        volume: if meeting.volume.is_some() || meeting.volume_delta.is_some() {
            target.volume
        } else {
            None
        },
        mic_muted: None,
        mic_level: None,
        power: meeting.power_profile.as_ref().and(target.power.clone()),
        dnd: meeting.dnd.as_ref().and(target.dnd.clone()),
    }
}

/// Do Not Disturb when a call's meeting ends: as it was before the call,
/// unless it was changed during the call (NOW is not what meeting set):
/// then the change stays. `None`: the mode's own.
pub fn dnd_after_call(
    now: Option<String>,
    meeting: Option<String>,
    before: Option<String>,
) -> Option<String> {
    match (now, meeting) {
        (Some(n), Some(m)) if n != m => Some(n),
        _ => before,
    }
}

/// Whether the screen is kept awake by the mode: its definition, or
/// presenting (by hand or NIRUPRES).
pub fn wants_idle(def: Option<&ModeDef>, presenting: bool) -> bool {
    presenting || def.and_then(|d| d.idle_inhibit).unwrap_or(false)
}

/// One display's brightness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    pub name: String,
    /// `backlight` or `ddc`.
    pub kind: String,
    pub percent: u32,
    pub label: String,
}

/// What the effects change, so the rules can be tested without a desktop.
/// A thing this computer lacks answers `None` (or an empty list) and is
/// skipped.
pub trait Backend {
    fn displays(&mut self) -> Vec<Display>;
    fn set_brightness(&mut self, display: &str, percent: u32) -> Result<(), String>;
    fn night_light(&mut self) -> Option<NightLightState>;
    fn set_night_light(&mut self, t: &NightTarget) -> Result<(), String>;
    /// `(percent, muted)` of the default output.
    fn volume(&mut self) -> Option<(u32, bool)>;
    fn set_volume(&mut self, percent: u32) -> Result<(), String>;
    /// `(percent, muted)` of the default microphone.
    fn mic(&mut self) -> Option<(u32, bool)>;
    fn set_mic_level(&mut self, percent: u32) -> Result<(), String>;
    fn set_mic_muted(&mut self, muted: bool) -> Result<(), String>;
    /// The active profile and the available ones.
    fn power(&mut self) -> Option<(String, Vec<String>)>;
    /// The power profile a baseline keeps (0.53): the active one when the
    /// user chose it, [`AUTO_POWER`] when the battery settings choose it.
    fn power_for_baseline(&mut self) -> Option<String> {
        self.power().map(|p| p.0)
    }
    /// `by_mode`: the mode chose it; otherwise it is the baseline and the
    /// battery settings may decide.
    fn set_power(&mut self, profile: &str, by_mode: bool) -> Result<(), String>;
    fn dnd(&mut self) -> Option<String>;
    fn set_dnd(&mut self, level: &str) -> Result<(), String>;
}

/// A baseline `power_profile` that leaves the profile to the battery
/// settings (`[battery] auto_profile`). NIRUWM 0.53 writes it instead of the
/// active profile when the automation chose that profile: before, a
/// `niructl mode baseline save` on battery stored `power-saver`, and every
/// mode change put it back, even on AC.
pub const AUTO_POWER: &str = "auto";

/// What `capture` stores for the power profile: `auto` when the battery
/// settings decide (and nothing was chosen by hand since the last plug or
/// unplug), otherwise the active profile.
pub fn capture_power(active: String, auto_decides: bool, held: bool) -> String {
    if auto_decides && !held {
        AUTO_POWER.to_string()
    } else {
        active
    }
}

/// The profile to put back for a baseline's `power_profile` (a mode did not
/// choose one), or None to leave the profile alone:
/// - a profile chosen by hand (`held`, until the next plug or unplug) stays;
/// - with the automatic profile on (`auto`), the battery settings decide;
/// - `auto` with the automation off leaves it alone;
/// - `power-saver` on AC that equals `[battery] profile_on_battery` is taken
///   for one the automation set before 0.53 and is not pinned on AC;
/// - otherwise the baseline's own.
pub fn baseline_power(
    baseline: &str,
    auto: Option<&str>,
    held: bool,
    source: &str,
    battery_profile: &str,
) -> Option<String> {
    if held {
        return None;
    }
    if let Some(t) = auto {
        return Some(t.to_string());
    }
    if baseline == AUTO_POWER
        || (source == "ac" && baseline == "power-saver" && battery_profile.trim() == "power-saver")
    {
        return None;
    }
    Some(baseline.to_string())
}

/// The current state as a baseline.
pub fn capture(b: &mut dyn Backend) -> Baseline {
    let (volume, mic) = (b.volume(), b.mic());
    Baseline {
        brightness: b
            .displays()
            .into_iter()
            .map(|d| (d.name, d.percent))
            .collect(),
        night_light: b.night_light(),
        volume: volume.map(|v| v.0),
        mic_level: mic.map(|m| m.0),
        mic_muted: mic.map(|m| m.1),
        power_profile: b.power_for_baseline(),
        dnd: b.dnd(),
    }
}

/// Make the computer look like T. Returns what failed, in words; the rest
/// is applied regardless.
pub fn apply(b: &mut dyn Backend, t: &Target) -> Vec<String> {
    let mut errors = Vec::new();
    let mut note = |what: String, r: Result<(), String>| {
        if let Err(e) = r {
            errors.push(format!("{what}: {e}"));
        }
    };
    if let Some((profile, by_mode)) = &t.power {
        if let Some((active, available)) = b.power() {
            let known =
                available.iter().any(|p| p == profile) || (profile == AUTO_POWER && !by_mode);
            if known && (active != *profile || !*by_mode) {
                let r = b.set_power(profile, *by_mode);
                note(format!("power profile {profile}"), r);
            }
        }
    }
    for (display, percent) in &t.brightness {
        let r = b.set_brightness(display, *percent);
        note(format!("brightness {display}"), r);
    }
    if let Some(n) = &t.night_light {
        let r = b.set_night_light(n);
        note("night light".into(), r);
    }
    if let Some(v) = t.volume {
        let r = b.set_volume(v);
        note("volume".into(), r);
    }
    if let Some(v) = t.mic_level {
        let r = b.set_mic_level(v);
        note("microphone level".into(), r);
    }
    if let Some(m) = t.mic_muted {
        let r = b.set_mic_muted(m);
        note("microphone mute".into(), r);
    }
    if let Some(level) = &t.dnd {
        if b.dnd().as_deref() != Some(level.as_str()) {
            let r = b.set_dnd(level);
            note(format!("do not disturb {level}"), r);
        }
    }
    errors
}

/// The level in a `nirunotify --dnd status` answer: `dnd on until 21:00`
/// is `on`; an older answer (`on`, `dnd: on`) works too.
pub fn dnd_level(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == ':')
        .filter(|w| !w.is_empty())
        .collect();
    let level = match words.as_slice() {
        ["dnd", level, ..] => *level,
        [level, ..] => *level,
        [] => return None,
    };
    match level {
        "off" | "false" => Some("off".into()),
        "on" | "true" | "meeting" | "hold" => Some(if level == "true" {
            "on".into()
        } else {
            level.into()
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mode icons must be Font Awesome 4 glyphs (U+F000..U+F2E0): every
    /// Nerd Font has them and so does a host with only Font Awesome 4.
    #[test]
    fn mode_icons_are_font_awesome_4_glyphs() {
        for m in MODES {
            assert!(
                m.icon
                    .chars()
                    .all(|c| (0xf000..=0xf2e0).contains(&u32::from(c))),
                "{}: {:?}",
                m.name,
                m.icon
            );
        }
        assert!(CUSTOM_GLYPH
            .chars()
            .all(|c| (0xf000..=0xf2e0).contains(&u32::from(c))));
    }

    #[test]
    fn every_mode_has_its_nirufont_icon() {
        for m in MODES {
            assert!(nirufont_icons::by_name(m.nirufont).is_some(), "{}", m.name);
        }
        assert_eq!(MODES[3].nirufont, "eye-off");
        assert_eq!(MODES[5].nirufont, "night-light");
        assert_eq!(MODES[0].nirufont, "mode-normal");
    }

    #[test]
    fn the_built_in_modes_are_in_menu_order() {
        let names: Vec<&str> = MODES.iter().map(|m| m.name).collect();
        assert_eq!(names, BUILTIN_MODES);
        let all = catalog(&ModesConfig::default());
        assert_eq!(all[3].label, "Strict focus");
        assert_eq!(all[3].bar(), "strict");
        assert_eq!(find(&all, "focus").unwrap().bar(), "quiet");
        assert_eq!(find(&all, "evening").unwrap().bar(), "full");
        for alias in ["normal", "clear", "default"] {
            assert_eq!(find(&all, alias).unwrap().name, "default");
        }
    }

    fn layers(manual: Option<&str>) -> Layers {
        Layers {
            manual: manual.map(str::to_string),
            ..Layers::default()
        }
    }

    #[test]
    fn auto_studio_wins_then_the_manual_choice_then_presenting() {
        let mut l = layers(Some("focus"));
        assert_eq!(resolve(&l), ("focus".into(), "manual".into()));
        l.studio_on = true;
        l.studio_auto = true;
        l.studio_reason = "reaper".into();
        assert_eq!(resolve(&l), ("studio".into(), "auto:reaper".into()));
        assert_eq!(active_layers(&l), vec!["studio", "focus"]);
        l.studio_auto = false;
        assert_eq!(resolve(&l).0, "focus");
        let mut p = layers(None);
        p.presenting = true;
        p.present_auto = true;
        assert_eq!(resolve(&p), ("present".into(), "auto:nirupres".into()));
        assert_eq!(resolve(&layers(None)), ("default".into(), "manual".into()));
        assert_eq!(active_layers(&layers(None)), vec!["default"]);
        let mut call = layers(Some("meeting"));
        call.manual_auto = true;
        assert_eq!(resolve(&call), ("meeting".into(), "auto:call".into()));
    }

    #[test]
    fn the_manual_choice_round_trips_and_accepts_custom_names() {
        let m = Manual {
            name: "game".into(),
            until: Some(1_800_000_000),
            since: 1_799_999_000,
            by_hand: false,
            auto: false,
        };
        let hand = Manual {
            name: "studio".into(),
            by_hand: true,
            ..Manual::default()
        };
        assert_eq!(Manual::parse(&hand.format()), Some(hand));
        let call = Manual {
            name: "meeting".into(),
            since: 1_799_999_000,
            auto: true,
            ..Manual::default()
        };
        assert!(call.format().contains("via=call"));
        assert_eq!(Manual::parse(&call.format()), Some(call));
        assert_eq!(Manual::parse(&m.format()), Some(m.clone()));
        assert!(m.expired(1_800_000_000));
        assert!(!m.expired(1_799_999_999));
        assert_eq!(Manual::parse("version=1\nname=normal\n"), None);
        assert_eq!(Manual::parse("version=1\nname=default\n"), None);
        assert_eq!(
            Manual::parse("version=1\nname=reading\n").map(|m| m.name),
            Some("reading".into())
        );
        assert_eq!(Manual::parse("version=1\nname=Bad Name\n"), None);
        assert_eq!(Manual::parse(""), None);
    }

    fn config(text: &str) -> ModesConfig {
        let c = crate::config::Config::from_text(text).expect("config");
        c.modes
    }

    #[test]
    fn overrides_merge_onto_the_built_in_definition() {
        let modes = config(
            "[modes.focus]\nbrightness = 30\nminutes = 50\n[modes.evening]\nnight_light = 3000\nlabel = \"Night\"\n",
        );
        let all = catalog(&modes);
        let focus = find(&all, "focus").unwrap();
        assert_eq!(focus.def.brightness, Some(30));
        assert_eq!(focus.def.brightness_delta, None, "absolute replaces delta");
        assert_eq!(focus.def.dnd.as_deref(), Some("on"), "kept");
        assert_eq!(focus.def.minutes, Some(50));
        let evening = find(&all, "evening").unwrap();
        assert_eq!(evening.label, "Night");
        assert_eq!(
            evening.def.night_light,
            Some(NightLightSetting::Kelvin(3000))
        );
        assert_eq!(evening.def.volume_delta, Some(-10));
    }

    #[test]
    fn custom_modes_are_read_and_checked() {
        let modes = config(
            "[[modes.custom]]\nname = \"reading\"\nicon = \"night-light\"\nbrightness = 55\nnight_light = \"on\"\nbar = \"quiet\"\n\
             [[modes.custom]]\nname = \"late-call\"\nlabel = \"Late call\"\ndnd = \"meeting\"\nmic = \"unmute\"\n",
        );
        let all = catalog(&modes);
        assert_eq!(all.len(), MODES.len() + 2);
        let r = find(&all, "reading").unwrap();
        assert!(r.custom);
        assert_eq!(r.label, "Reading");
        assert_eq!(r.nirufont, "night-light");
        assert_eq!(r.bar(), "quiet");
        assert_eq!(find(&all, "late-call").unwrap().label, "Late call");
        for bad in [
            "[[modes.custom]]\nname = \"focus\"\n",
            "[[modes.custom]]\nname = \"normal\"\n",
            "[[modes.custom]]\nlabel = \"x\"\n",
            "[[modes.custom]]\nname = \"Bad\"\n",
            "[[modes.custom]]\nname = \"a\"\n[[modes.custom]]\nname = \"a\"\n",
            "[[modes.custom]]\nname = \"a\"\nicon = \"no-such-icon\"\n",
            "[[modes.custom]]\nname = \"a\"\ncolour = 1\n",
            "[modes.party]\ndnd = \"on\"\n",
            "[modes.focus]\nname = \"x\"\n",
            "[modes.focus]\ndnd = \"maybe\"\n",
            "[modes.focus]\nbrightness = 120\n",
            "[modes.focus]\nbrightness = 50\nbrightness_delta = 5\n",
            "[modes.evening]\nnight_light = 500\n",
            "[modes.evening]\nnight_light = \"warm\"\n",
            "[modes.focus]\nbar = \"hidden\"\n",
            "[modes.focus]\npower_profile = \"turbo\"\n",
            "[modes.focus]\nminutes = 5000\n",
        ] {
            assert!(
                crate::config::Config::from_text(bad).is_err(),
                "accepted: {bad}"
            );
        }
    }

    fn baseline() -> Baseline {
        Baseline {
            brightness: [("eDP-1".to_string(), 70), ("DP-1".to_string(), 50)]
                .into_iter()
                .collect(),
            night_light: Some(NightLightState {
                on: false,
                kelvin: None,
                schedule: false,
            }),
            volume: Some(45),
            mic_level: Some(80),
            mic_muted: Some(true),
            power_profile: Some("power-saver".into()),
            dnd: Some("off".into()),
        }
    }

    fn def(name: &str) -> ModeDef {
        find(&catalog(&ModesConfig::default()), name)
            .unwrap()
            .def
            .clone()
    }

    #[test]
    fn the_built_in_definitions_on_the_baseline() {
        let b = baseline();
        let evening = target(&b, &def("evening"));
        assert_eq!(evening.night_light, Some(NightTarget::On(Some(2700))));
        assert_eq!(evening.brightness["eDP-1"], 40);
        assert_eq!(evening.brightness["DP-1"], 40);
        assert_eq!(evening.volume, Some(35));
        assert_eq!(evening.dnd.as_deref(), Some("off"));
        let focus = target(&b, &def("focus"));
        assert_eq!(focus.brightness["eDP-1"], 55);
        assert_eq!(focus.dnd.as_deref(), Some("on"));
        assert_eq!(focus.volume, Some(45));
        let meeting = target(&b, &def("meeting"));
        assert_eq!(meeting.mic_muted, Some(false));
        assert_eq!(meeting.dnd.as_deref(), Some("meeting"));
        assert_eq!(meeting.power, Some(("balanced".into(), true)));
        assert!(wants_idle(Some(&def("meeting")), false));
        let strict = target(&b, &def("strict"));
        assert_eq!(strict.dnd.as_deref(), Some("hold"));
        let studio = target(&b, &def("studio"));
        assert_eq!(studio.power, Some(("performance".into(), true)));
        let default = target(&b, &def("default"));
        assert_eq!(default.power, Some(("power-saver".into(), false)));
        assert_eq!(default.mic_muted, Some(true));
        assert_eq!(default.night_light, Some(NightTarget::Off));
        // A delta never goes black, an absolute value is what it says.
        let mut dark = b.clone();
        dark.brightness.insert("eDP-1".into(), 10);
        assert_eq!(target(&dark, &def("focus")).brightness["eDP-1"], 5);
        // A schedule in the baseline comes back as the schedule.
        let mut sched = b.clone();
        sched.night_light = Some(NightLightState {
            on: true,
            kelvin: Some(3300),
            schedule: true,
        });
        assert_eq!(
            target(&sched, &def("default")).night_light,
            Some(NightTarget::Schedule)
        );
    }

    #[test]
    fn a_switch_never_stacks() {
        // Whatever came before, the target of B is the target of default
        // then B: the plan of a changed mode is the whole target.
        let b = baseline();
        let names = names(&catalog(&ModesConfig::default()));
        for a in &names {
            for bname in &names {
                let ta = target(&b, &def(a));
                let tb = target(&b, &def(bname));
                let rec_a = plan(&Record::default(), a, &ta, &[]).1;
                let rec_default = plan(
                    &Record::default(),
                    "default",
                    &target(&b, &def("default")),
                    &[],
                )
                .1;
                let via_a = plan(&rec_a, bname, &tb, &[]);
                let via_default = plan(&rec_default, bname, &tb, &[]);
                if a != bname && bname != "default" {
                    assert_eq!(via_a, via_default, "{a} -> {bname}");
                    assert_eq!(via_a.0, tb);
                }
            }
        }
        // Meeting then evening does not keep meeting's microphone.
        let after = plan(
            &Record {
                applied: Some("meeting".into()),
                ..Record::default()
            },
            "evening",
            &target(&b, &def("evening")),
            &[],
        )
        .0;
        assert_eq!(after.mic_muted, Some(true));
        assert_eq!(after.dnd.as_deref(), Some("off"));
        assert_eq!(after.power, Some(("power-saver".into(), false)));
    }

    #[test]
    fn the_same_mode_again_changes_nothing_until_a_layer_lets_go() {
        let b = baseline();
        let t = target(&b, &def("focus"));
        // Studio holds DND and power when focus is chosen.
        let held = held_by_layers(true, false);
        let (first, rec) = plan(&Record::default(), "focus", &t, &held);
        assert_eq!(first.dnd, None);
        assert_eq!(first.power, None);
        assert_eq!(first.brightness, t.brightness);
        assert_eq!(rec.held, vec![Held::Dnd, Held::Power]);
        // Still held: nothing.
        let (again, rec2) = plan(&rec, "focus", &t, &held);
        assert_eq!(again, Target::default());
        assert_eq!(rec2, rec);
        // Studio ends: only DND and power come back.
        let (freed, rec3) = plan(&rec2, "focus", &t, &[]);
        assert_eq!(freed.dnd.as_deref(), Some("on"));
        assert_eq!(freed.power, Some(("power-saver".into(), false)));
        assert!(freed.brightness.is_empty());
        assert!(rec3.held.is_empty());
        let (none, _) = plan(&rec3, "focus", &t, &[]);
        assert_eq!(none, Target::default());
        // Presenting holds DND only.
        assert_eq!(held_by_layers(false, true), vec![Held::Dnd]);
    }

    #[test]
    fn a_calls_meeting_changes_only_what_meeting_defines_and_never_the_microphone() {
        let mut b = baseline();
        b.mic_muted = Some(true);
        b.dnd = Some("off".into());
        b.power_profile = Some("power-saver".into());
        let meeting = builtin_def("meeting");
        let full = target(&b, &meeting);
        assert_eq!(full.mic_muted, Some(false), "meeting by hand unmutes");
        let call = call_keys(&full, &meeting);
        assert_eq!(call.mic_muted, None);
        assert_eq!(call.mic_level, None);
        assert_eq!(call.dnd.as_deref(), Some("meeting"));
        assert_eq!(call.power, Some(("balanced".into(), true)));
        assert!(call.brightness.is_empty());
        assert_eq!(call.volume, None);
        assert_eq!(call.night_light, None);
        // The way back: the same keys of the mode before.
        let back = call_keys(&target(&b, &builtin_def("focus")), &meeting);
        assert_eq!(back.dnd.as_deref(), Some("on"));
        assert_eq!(back.power, Some(("power-saver".into(), false)));
        assert!(
            back.brightness.is_empty(),
            "focus's dimming was never undone"
        );
        // A meeting the user gave a brightness changes it, both ways.
        let bright = ModeDef {
            brightness: Some(80),
            ..meeting.clone()
        };
        assert!(!call_keys(&target(&b, &bright), &bright)
            .brightness
            .is_empty());
    }

    #[test]
    fn dnd_comes_back_as_before_the_call_unless_changed_during_it() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(dnd_after_call(s("meeting"), s("meeting"), s("on")), s("on"));
        assert_eq!(
            dnd_after_call(s("meeting"), s("meeting"), s("off")),
            s("off")
        );
        // Turned off by hand during the call: stays off.
        assert_eq!(dnd_after_call(s("off"), s("meeting"), s("on")), s("off"));
        // Unknown now (no notifier): what it was.
        assert_eq!(dnd_after_call(None, s("meeting"), s("on")), s("on"));
        assert_eq!(dnd_after_call(s("meeting"), s("meeting"), None), None);
    }

    #[test]
    fn records_round_trip_and_read_the_old_format() {
        let r = Record {
            applied: Some("strict".into()),
            held: vec![Held::Dnd],
            legacy: None,
            by_hand: true,
            dnd_before: None,
        };
        assert_eq!(Record::parse(&r.format()), r);
        let call = Record {
            applied: Some("meeting".into()),
            dnd_before: Some("on".into()),
            ..Record::default()
        };
        assert_eq!(Record::parse(&call.format()), call);
        let old =
            Record::parse("version=1\ndnd=1\nidle=0\npower_prev=balanced\npower_set=performance\n");
        assert_eq!(old.applied, None);
        let owned = old.legacy.unwrap();
        let mut b = baseline();
        b.dnd = Some("on".into());
        b.power_profile = Some("performance".into());
        owned.correct(&mut b);
        assert_eq!(b.dnd.as_deref(), Some("off"));
        assert_eq!(b.power_profile.as_deref(), Some("balanced"));
        assert_eq!(Record::parse(""), Record::default());
    }

    #[test]
    fn the_baseline_file_round_trips() {
        let b = baseline();
        let text = b.to_text();
        assert!(text.contains("[brightness]"));
        assert_eq!(Baseline::from_text(&text).unwrap(), b);
        let empty = Baseline::default();
        assert_eq!(Baseline::from_text(&empty.to_text()).unwrap(), empty);
        assert!(Baseline::from_text("volume = \"loud\"").is_err());
    }

    #[test]
    fn dnd_levels_old_and_new() {
        assert_eq!(dnd_level("dnd on").as_deref(), Some("on"));
        assert_eq!(dnd_level("dnd hold until 21:30").as_deref(), Some("hold"));
        assert_eq!(dnd_level("dnd meeting").as_deref(), Some("meeting"));
        assert_eq!(dnd_level("dnd off\n").as_deref(), Some("off"));
        assert_eq!(dnd_level("on").as_deref(), Some("on"));
        assert_eq!(dnd_level("true").as_deref(), Some("on"));
        assert_eq!(dnd_level("").as_deref(), None);
    }

    /// A computer in memory, recording every change.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub displays: Vec<Display>,
        pub night: Option<NightLightState>,
        pub volume: Option<(u32, bool)>,
        pub mic: Option<(u32, bool)>,
        pub power: Option<(String, Vec<String>)>,
        pub dnd: Option<String>,
        pub calls: Vec<String>,
        /// The battery settings choose the profile.
        pub power_auto: bool,
    }

    impl Backend for Fake {
        fn displays(&mut self) -> Vec<Display> {
            self.displays.clone()
        }
        fn set_brightness(&mut self, display: &str, percent: u32) -> Result<(), String> {
            self.calls.push(format!("brightness {display} {percent}"));
            for d in &mut self.displays {
                if d.name == display {
                    d.percent = percent;
                }
            }
            Ok(())
        }
        fn night_light(&mut self) -> Option<NightLightState> {
            self.night.clone()
        }
        fn set_night_light(&mut self, t: &NightTarget) -> Result<(), String> {
            self.calls.push(format!("night {t:?}"));
            Ok(())
        }
        fn volume(&mut self) -> Option<(u32, bool)> {
            self.volume
        }
        fn set_volume(&mut self, percent: u32) -> Result<(), String> {
            self.calls.push(format!("volume {percent}"));
            Ok(())
        }
        fn mic(&mut self) -> Option<(u32, bool)> {
            self.mic
        }
        fn set_mic_level(&mut self, percent: u32) -> Result<(), String> {
            self.calls.push(format!("mic level {percent}"));
            Ok(())
        }
        fn set_mic_muted(&mut self, muted: bool) -> Result<(), String> {
            self.calls.push(format!("mic muted {muted}"));
            Ok(())
        }
        fn power(&mut self) -> Option<(String, Vec<String>)> {
            self.power.clone()
        }
        fn power_for_baseline(&mut self) -> Option<String> {
            let auto = self.power_auto;
            self.power().map(|p| capture_power(p.0, auto, false))
        }
        fn set_power(&mut self, profile: &str, by_mode: bool) -> Result<(), String> {
            self.calls.push(format!("power {profile} {by_mode}"));
            if let Some(p) = &mut self.power {
                p.0 = profile.into();
            }
            Ok(())
        }
        fn dnd(&mut self) -> Option<String> {
            self.dnd.clone()
        }
        fn set_dnd(&mut self, level: &str) -> Result<(), String> {
            self.calls.push(format!("dnd {level}"));
            self.dnd = Some(level.into());
            Ok(())
        }
    }

    #[test]
    fn the_baseline_never_keeps_a_profile_the_battery_chose() {
        // Saved on battery while the automation had set power-saver: auto.
        assert_eq!(capture_power("power-saver".into(), true, false), AUTO_POWER);
        // Chosen by hand, or no automation: the active one.
        assert_eq!(
            capture_power("power-saver".into(), true, true),
            "power-saver"
        );
        assert_eq!(
            capture_power("performance".into(), false, false),
            "performance"
        );
        let mut f = Fake {
            power: Some(("power-saver".into(), vec!["power-saver".into()])),
            power_auto: true,
            ..Fake::default()
        };
        assert_eq!(capture(&mut f).power_profile.as_deref(), Some(AUTO_POWER));
    }

    #[test]
    fn a_baseline_profile_gives_way_to_the_battery_settings() {
        // The automation decides: its profile, whatever the baseline says.
        assert_eq!(
            baseline_power("power-saver", Some("balanced"), false, "ac", "power-saver").as_deref(),
            Some("balanced")
        );
        assert_eq!(
            baseline_power(
                AUTO_POWER,
                Some("balanced"),
                false,
                "battery",
                "power-saver"
            )
            .as_deref(),
            Some("balanced")
        );
        // A profile chosen by hand holds.
        assert_eq!(
            baseline_power("power-saver", Some("balanced"), true, "ac", "power-saver"),
            None
        );
        // Automation off: auto leaves it alone, an old power-saver is not
        // pinned on AC, anything else is the user's own.
        assert_eq!(
            baseline_power(AUTO_POWER, None, false, "ac", "power-saver"),
            None
        );
        assert_eq!(
            baseline_power("power-saver", None, false, "ac", "power-saver"),
            None
        );
        assert_eq!(
            baseline_power("power-saver", None, false, "battery", "power-saver").as_deref(),
            Some("power-saver")
        );
        assert_eq!(
            baseline_power("power-saver", None, false, "ac", "keep").as_deref(),
            Some("power-saver")
        );
        assert_eq!(
            baseline_power("performance", None, false, "ac", "power-saver").as_deref(),
            Some("performance")
        );
        // apply() passes `auto` on to the backend, which resolves it.
        let mut f = Fake {
            power: Some((
                "power-saver".into(),
                vec!["balanced".into(), "power-saver".into()],
            )),
            ..Fake::default()
        };
        let t = Target {
            power: Some((AUTO_POWER.into(), false)),
            ..Target::default()
        };
        assert!(apply(&mut f, &t).is_empty());
        assert!(f.calls.contains(&"power auto false".to_string()));
        // A mode never asks for `auto`.
        f.calls.clear();
        let t = Target {
            power: Some((AUTO_POWER.into(), true)),
            ..Target::default()
        };
        apply(&mut f, &t);
        assert!(f.calls.is_empty());
    }

    #[test]
    fn capture_takes_only_what_the_computer_has() {
        let mut bare = Fake::default();
        assert_eq!(capture(&mut bare), Baseline::default());
        let mut full = Fake {
            displays: vec![Display {
                name: "eDP-1".into(),
                kind: "backlight".into(),
                percent: 64,
                label: "Built-in".into(),
            }],
            volume: Some((30, false)),
            mic: Some((90, true)),
            power: Some(("balanced".into(), vec!["balanced".into()])),
            dnd: Some("off".into()),
            ..Fake::default()
        };
        let b = capture(&mut full);
        assert_eq!(b.brightness["eDP-1"], 64);
        assert_eq!(b.volume, Some(30));
        assert_eq!(b.mic_level, Some(90));
        assert_eq!(b.mic_muted, Some(true));
        assert_eq!(b.power_profile.as_deref(), Some("balanced"));
        assert_eq!(b.night_light, None);
        assert!(full.calls.is_empty(), "capture changes nothing");
    }

    #[test]
    fn apply_skips_what_is_missing_and_unknown_profiles() {
        let b = baseline();
        let mut f = Fake {
            power: Some((
                "balanced".into(),
                vec!["balanced".into(), "power-saver".into()],
            )),
            dnd: Some("off".into()),
            ..Fake::default()
        };
        let errors = apply(&mut f, &target(&b, &def("game")));
        assert!(errors.is_empty());
        // No performance profile here, DND set, the rest recorded.
        assert!(!f.calls.iter().any(|c| c.starts_with("power performance")));
        assert!(f.calls.contains(&"dnd on".to_string()));
        f.calls.clear();
        apply(&mut f, &target(&b, &def("default")));
        assert!(f.calls.contains(&"power power-saver false".to_string()));
        assert!(f.calls.contains(&"dnd off".to_string()));
        assert!(f.calls.contains(&"mic muted true".to_string()));
    }
}
