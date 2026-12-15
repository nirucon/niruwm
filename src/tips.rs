//! NIRUX tips (`niructl tip`, NIRUWM 0.51): one short tip a day about a
//! feature, at the first login or unlock of the day.
//!
//! The catalogue ships with the NIRUX manual (`current/manual/tips.toml`,
//! checked against the real keys, commands, settings and manual headings by
//! nirux `tests/tips.sh` before every release). On top of it this module
//! makes a tip for every default key binding no catalogue tip covers, from
//! the live key table, so the keys are always the user's own: a tip names
//! `{key:ACTION}` and shows whatever keys run ACTION now, and a tip whose
//! action has no key at all is left out.
//!
//! Everything here is local: the catalogue, the settings
//! (`~/.config/nirux/tips.toml`), and the state (`~/.local/state/nirux/tips`:
//! which tips were shown and when). Nothing leaves the machine.
//!
//! This file is pure logic (parsing, choosing, rendering) so it can be
//! tested without a session; `ctl/tips.rs` reads the files, asks the
//! session whether now is a good moment, and sends the notification.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// The NIRUWM verbs of a numbered family (`tag 3`): no tip each.
const FAMILIES: &[&str] = &[
    "tag",
    "movetotag",
    "toggletag",
    "togglemovetotag",
    "scratchpad",
    "scratchpad_send",
    "focus_dir",
    "swap_dir",
    "move_float",
    "resize_float",
    "focusmon",
    "tagmon",
];

/// Actions too basic or too physical for a tip of their own.
const NO_TIP: &[&str] = &[
    "media_key",
    "brightness_step",
    "close",
    "quit",
    "focus_next",
    "focus_prev",
    "terminal",
    "lock",
    "reload",
];

/// Where a generated key tip's "Show more" goes.
pub const KEYS_MANUAL: &str = "15-key-bindings.md#all-key-bindings";

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Tip {
    pub id: String,
    pub since: String,
    pub title: String,
    pub text: String,
    pub manual: String,
    /// The settings the tip names (checked by the nirux test; unused here).
    #[serde(default)]
    pub config: Vec<String>,
    /// Signs that the feature is already in use: the tip is skipped.
    #[serde(default)]
    pub used: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    tip: Vec<Tip>,
}

/// The catalogue file's tips. Tips with an empty id or text are dropped.
pub fn parse_catalogue(text: &str) -> Result<Vec<Tip>, String> {
    let file: File = toml::from_str(text).map_err(|e| format!("tips.toml: {e}"))?;
    let mut seen = BTreeSet::new();
    Ok(file
        .tip
        .into_iter()
        .filter(|t| !t.id.is_empty() && !t.text.is_empty() && seen.insert(t.id.clone()))
        .collect())
}

/// One key binding of the live table, as the tips need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub action: String,
    pub label: String,
    /// The built-in description (the cheat sheet's words).
    pub description: String,
    pub group: String,
}

/// action -> the labels of every key that runs it, in table order.
pub fn key_map(keys: &[Key]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for k in keys {
        let labels = map.entry(k.action.clone()).or_default();
        if !labels.contains(&k.label) {
            labels.push(k.label.clone());
        }
    }
    map
}

/// The actions a text names with `{key:ACTION}`.
pub fn key_refs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        let inner = &rest[start + 1..start + len];
        if let Some(action) = inner.strip_prefix("key:") {
            out.push(action.to_string());
        }
        rest = &rest[start + len + 1..];
    }
    out
}

/// The text with `{key:ACTION}` replaced by the user's keys (at most two,
/// "A or B") and `{cmd:LINE}` by the command line. `None` when an action
/// has no key: the tip would tell of a key that does nothing.
pub fn render(text: &str, keys: &BTreeMap<String, Vec<String>>) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            return Some(out);
        };
        let inner = &rest[start + 1..start + len];
        if let Some(action) = inner.strip_prefix("key:") {
            let labels = keys.get(action).filter(|l| !l.is_empty())?;
            let shown: Vec<&str> = labels.iter().take(2).map(String::as_str).collect();
            out.push_str(&shown.join(" or "));
        } else if let Some(cmd) = inner.strip_prefix("cmd:") {
            out.push_str(cmd);
        } else {
            out.push_str(&rest[start..start + len + 1]);
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// A tip for every default key binding the catalogue does not cover.
/// `defaults` are the actions NIRUWM binds by default; keys of the user's
/// own actions are theirs and need no tip.
pub fn key_tips(keys: &[Key], defaults: &BTreeSet<String>, catalogue: &[Tip]) -> Vec<Tip> {
    let covered: BTreeSet<String> = catalogue.iter().flat_map(|t| key_refs(&t.text)).collect();
    let mut done = BTreeSet::new();
    let mut out = Vec::new();
    for k in keys {
        let verb = k.action.split_whitespace().next().unwrap_or("");
        if !defaults.contains(&k.action)
            || covered.contains(&k.action)
            || FAMILIES.contains(&verb)
            || NO_TIP.contains(&verb)
            || k.group == "Hardware keys"
            || k.description.trim().is_empty()
            || !done.insert(k.action.clone())
        {
            continue;
        }
        let description = k.description.trim().trim_end_matches('.');
        out.push(Tip {
            id: format!("key-{}", k.action.replace(' ', "-")),
            since: String::new(),
            title: description.to_string(),
            text: format!(
                "Press {{key:{}}}. Every key is in the cheat sheet and in the manual.",
                k.action
            ),
            manual: KEYS_MANUAL.into(),
            config: Vec::new(),
            used: Vec::new(),
        });
    }
    out
}

/// "0.15.33" as numbers; anything unreadable is the oldest.
pub fn version(v: &str) -> (u32, u32, u32) {
    let mut parts = v.trim().split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Frequency {
    #[default]
    Daily,
    Weekly,
    /// Only tips about what the last update brought.
    Updates,
}

impl Frequency {
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim() {
            "daily" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            "updates" | "after-updates" => Some(Self::Updates),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Updates => "updates",
        }
    }
}

/// `[tips]` of `~/.config/nirux/tips.toml`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// `None`: not set, on except on a server or kiosk machine.
    pub enabled: Option<bool>,
    pub frequency: Frequency,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    #[serde(default)]
    tips: SettingsTable,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsTable {
    enabled: Option<bool>,
    frequency: Option<String>,
}

pub fn parse_settings(text: &str) -> Result<Settings, String> {
    let file: SettingsFile = toml::from_str(text).map_err(|e| format!("tips.toml: {e}"))?;
    let frequency = match file.tips.frequency.as_deref() {
        None => Frequency::Daily,
        Some(word) => Frequency::parse(word).ok_or_else(|| {
            format!("tips.toml: frequency must be daily, weekly or updates, not {word:?}")
        })?,
    };
    Ok(Settings {
        enabled: file.tips.enabled,
        frequency,
    })
}

/// `~/.local/state/nirux/tips`: what was shown, when, and from which
/// NIRUX version on tips count as new.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Ids shown since the round began (a round ends when all were shown).
    pub shown: Vec<String>,
    /// Local day number (days since 1970 in local time) of the last tip.
    pub last_day: Option<i64>,
    /// The NIRUX version seen at the last run.
    pub version: String,
    /// The version before the last update: tips newer than this are new.
    pub new_after: String,
}

impl State {
    pub fn parse(text: &str) -> Self {
        let mut s = State::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("shown", v)) => {
                    s.shown = v
                        .split(',')
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                        .collect()
                }
                Some(("last_day", v)) => s.last_day = v.trim().parse().ok(),
                Some(("version", v)) => s.version = v.trim().to_string(),
                Some(("new_after", v)) => s.new_after = v.trim().to_string(),
                _ => {}
            }
        }
        s
    }

    pub fn format(&self) -> String {
        let mut out = format!(
            "# NIRUX tips (niructl tip): local only\nversion={}\nnew_after={}\nshown={}\n",
            self.version,
            self.new_after,
            self.shown.join(",")
        );
        if let Some(day) = self.last_day {
            out.push_str(&format!("last_day={day}\n"));
        }
        out
    }

    /// Note the installed NIRUX version: after an update, the tips of the
    /// versions in between become new. The first run marks nothing new.
    pub fn see_version(&mut self, installed: &str) {
        if installed.is_empty() || installed == self.version {
            return;
        }
        self.new_after = if self.version.is_empty() {
            installed.to_string()
        } else {
            std::mem::take(&mut self.version)
        };
        self.version = installed.to_string();
    }

    /// Whether a tip is due on local day `today` at this frequency.
    pub fn due(&self, frequency: Frequency, today: i64) -> bool {
        match self.last_day {
            None => true,
            Some(last) => match frequency {
                Frequency::Daily | Frequency::Updates => today > last,
                Frequency::Weekly => today >= last + 7,
            },
        }
    }

    pub fn is_new(&self, tip: &Tip) -> bool {
        !tip.since.is_empty()
            && !self.new_after.is_empty()
            && version(&tip.since) > version(&self.new_after)
    }
}

/// The next tip: new ones first (oldest version first), then the
/// catalogue in order, then the key tips. A tip already shown in this round
/// or `skip`ped (in use, no key) is passed over. When every tip has been
/// shown the round starts again, except with `Frequency::Updates`, which
/// shows only new tips once.
pub fn pick<'a>(
    tips: &'a [Tip],
    state: &State,
    frequency: Frequency,
    skip: &dyn Fn(&Tip) -> bool,
) -> Option<(&'a Tip, bool)> {
    let fresh = |t: &&Tip| !state.shown.contains(&t.id) && !skip(t);
    let mut new: Vec<&Tip> = tips
        .iter()
        .filter(|t| state.is_new(t))
        .filter(fresh)
        .collect();
    new.sort_by_key(|t| version(&t.since));
    if let Some(t) = new.first() {
        return Some((t, false));
    }
    if frequency == Frequency::Updates {
        return None;
    }
    if let Some(t) = tips.iter().find(fresh) {
        return Some((t, false));
    }
    // A new round: everything again (the caller clears `shown`).
    tips.iter().find(|t| !skip(t)).map(|t| (t, true))
}

/// One `used` sign: `config:FILE:KEY`, `config:FILE:KEY=VALUE`,
/// `config:FILE:KEY!=VALUE` or `state:PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sign {
    Set {
        file: String,
        key: String,
    },
    Is {
        file: String,
        key: String,
        value: String,
    },
    IsNot {
        file: String,
        key: String,
        value: String,
    },
    State(String),
}

pub fn parse_sign(text: &str) -> Option<Sign> {
    if let Some(path) = text.strip_prefix("state:") {
        let ok = !path.is_empty() && !path.starts_with('/') && !path.contains("..");
        return ok.then(|| Sign::State(path.to_string()));
    }
    let rest = text.strip_prefix("config:")?;
    let (file, key) = rest.split_once(':')?;
    let file = file.to_string();
    if let Some((key, value)) = key.split_once("!=") {
        return Some(Sign::IsNot {
            file,
            key: key.into(),
            value: value.into(),
        });
    }
    if let Some((key, value)) = key.split_once('=') {
        return Some(Sign::Is {
            file,
            key: key.into(),
            value: value.into(),
        });
    }
    Some(Sign::Set {
        file,
        key: key.into(),
    })
}

/// The config file a sign's FILE names, relative to `~/.config`.
pub fn config_file(name: &str) -> Option<&'static str> {
    Some(match name {
        "niruwm" => "niruwm/config.toml",
        "appearance" => "niruwm/appearance.toml",
        "sounds" => "nirux/sounds.toml",
        "nirulock" => "niruui/lock.toml",
        "niruscreensaver" => "niruui/screensaver.toml",
        "nirunotify" => "nirunotify/config.toml",
        "nirulauncher" => "nirulauncher/config.toml",
        _ => return None,
    })
}

/// The dotted KEY of a parsed TOML document, as text (strings bare).
pub fn lookup(doc: &toml::Value, key: &str) -> Option<String> {
    let mut v = doc;
    for part in key.split('.') {
        v = v.get(part)?;
    }
    Some(match v {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

/// Whether a sign holds, given a reader for config files and a test for
/// state paths.
pub fn sign_holds(
    sign: &Sign,
    config: &dyn Fn(&str) -> Option<toml::Value>,
    state_exists: &dyn Fn(&str) -> bool,
) -> bool {
    match sign {
        Sign::State(path) => state_exists(path),
        Sign::Set { file, key } => config(file).is_some_and(|d| lookup(&d, key).is_some()),
        Sign::Is { file, key, value } => {
            config(file).and_then(|d| lookup(&d, key)).as_deref() == Some(value.as_str())
        }
        Sign::IsNot { file, key, value } => config(file)
            .and_then(|d| lookup(&d, key))
            .is_some_and(|v| v != *value),
    }
}

/// DMI chassis types of servers and blades: tips are off there unless
/// turned on in the settings.
pub fn server_chassis(chassis_type: &str) -> bool {
    matches!(
        chassis_type.trim().parse::<u32>(),
        Ok(17 | 23 | 25 | 28 | 29)
    )
}

/// The desktop modes a tip may interrupt: the normal desktop and the
/// evening. Meeting (also the automatic one), focus, strict, studio,
/// present, game and custom modes are left alone.
pub fn mode_allows(mode: &str) -> bool {
    matches!(mode.trim(), "" | "default" | "normal" | "clear" | "evening")
}

/// NIRUNOTIFY's Do Not Disturb state file (`~/.local/state/nirunotify/dnd`)
/// says a level is on at `now` in boot `boot` (the same rules NIRUNOTIFY
/// reads it with: a timed level runs until its end, an untimed one until
/// the next boot).
pub fn dnd_on(text: &str, now: u64, boot: &str) -> bool {
    let mut level = "off";
    let mut until: Option<u64> = None;
    let mut file_boot = "";
    for line in text.lines() {
        match line.split_once('=') {
            Some(("level", v)) => level = v.trim(),
            Some(("until", v)) => until = v.trim().parse().ok(),
            Some(("boot", v)) => file_boot = v.trim(),
            _ => {}
        }
    }
    if level == "off" || level.is_empty() {
        return false;
    }
    match until {
        Some(t) => t > now,
        None => !file_boot.is_empty() && file_boot == boot,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOGUE: &str = r#"
# a comment
[[tip]]
id = "reopen-closed"
since = "0.15.29"
title = "Reopen a closed window"
text = "Closed a window by mistake? {key:reopen_closed} brings it back."
manual = "02-windows-and-layouts.md#reopen"

[[tip]]
id = "styles"
since = "0.15.31"
title = "Workspace styles"
text = "{key:shell niructl bar workspaces style next} switches the style. Or {cmd:niructl bar workspaces style retro}."
manual = "04-bar-and-quick-settings.md#styles"
config = ["niruwm:bar.workspaces.style"]
used = ["state:nirubar/workspaces.toml", "config:niruwm:bar.workspaces.style!=numbers"]

[[tip]]
id = "doctor"
since = "0.12.200"
title = "Ask the doctor"
text = "{cmd:nirux doctor} checks the installation."
manual = "13-troubleshooting.md#start-here"
"#;

    fn key(action: &str, label: &str, description: &str, group: &str) -> Key {
        Key {
            action: action.into(),
            label: label.into(),
            description: description.into(),
            group: group.into(),
        }
    }

    fn keys() -> Vec<Key> {
        vec![
            key(
                "reopen_closed",
                "Super+Shift+T",
                "Reopen the last closed window",
                "Focus and windows",
            ),
            key(
                "shell niructl bar workspaces style next",
                "Super+Alt+Shift+W",
                "Bar workspace style",
                "Layouts",
            ),
            key(
                "overview",
                "Super+E",
                "Overview of every workspace",
                "Workspaces",
            ),
            key("tag 1", "Super+1", "Go to workspace 1", "Workspaces"),
            key(
                "media_key XF86AudioMute",
                "XF86AudioMute",
                "Mute",
                "Hardware keys",
            ),
            key("my_own", "Super+F12", "Mine", "Apps and launchers"),
        ]
    }

    #[test]
    fn the_catalogue_parses_and_drops_repeats() {
        let mut text = CATALOGUE.to_string();
        text.push_str("\n[[tip]]\nid = \"doctor\"\nsince = \"1.0.0\"\ntitle = \"x\"\ntext = \"y\"\nmanual = \"z\"\n");
        let tips = parse_catalogue(&text).unwrap();
        assert_eq!(tips.len(), 3);
        assert_eq!(tips[1].used.len(), 2);
        assert_eq!(tips[2].since, "0.12.200");
    }

    #[test]
    fn keys_show_the_users_own_binding() {
        let mut k = keys();
        let map = key_map(&k);
        let tips = parse_catalogue(CATALOGUE).unwrap();
        assert_eq!(
            render(&tips[0].text, &map).unwrap(),
            "Closed a window by mistake? Super+Shift+T brings it back."
        );
        // Rebound: the default key unbound, another key added.
        k[0].label = "Super+Ctrl+Z".into();
        k.push(key(
            "reopen_closed",
            "Super+F9",
            "Reopen the last closed window",
            "Focus and windows",
        ));
        let map = key_map(&k);
        assert_eq!(
            render(&tips[0].text, &map).unwrap(),
            "Closed a window by mistake? Super+Ctrl+Z or Super+F9 brings it back."
        );
        // Unbound entirely: no tip about a key that does nothing.
        let map = key_map(&k[1..2]);
        assert_eq!(render(&tips[0].text, &map), None);
        assert_eq!(
            render(&tips[1].text, &map).unwrap(),
            "Super+Alt+Shift+W switches the style. Or niructl bar workspaces style retro."
        );
        assert_eq!(
            render("plain {other} text", &map).unwrap(),
            "plain {other} text"
        );
    }

    #[test]
    fn key_tips_cover_the_rest_of_the_defaults() {
        let tips = parse_catalogue(CATALOGUE).unwrap();
        let defaults: BTreeSet<String> = keys()
            .iter()
            .filter(|k| k.action != "my_own")
            .map(|k| k.action.clone())
            .collect();
        let made = key_tips(&keys(), &defaults, &tips);
        let ids: Vec<&str> = made.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["key-overview"]);
        assert_eq!(
            made[0].text,
            "Press {key:overview}. Every key is in the cheat sheet and in the manual."
        );
        assert_eq!(made[0].title, "Overview of every workspace");
        assert_eq!(made[0].manual, KEYS_MANUAL);
    }

    #[test]
    fn state_round_trips_and_counts_days() {
        let mut s = State {
            shown: vec!["a".into(), "b".into()],
            last_day: Some(20_000),
            version: "0.15.33".into(),
            new_after: "0.15.32".into(),
        };
        assert_eq!(State::parse(&s.format()), s);
        assert!(!s.due(Frequency::Daily, 20_000));
        assert!(s.due(Frequency::Daily, 20_001));
        assert!(!s.due(Frequency::Weekly, 20_006));
        assert!(s.due(Frequency::Weekly, 20_007));
        s.last_day = None;
        assert!(s.due(Frequency::Weekly, 1));
    }

    #[test]
    fn an_update_makes_the_tips_in_between_new() {
        let mut s = State::default();
        // The first run marks nothing new: the installed catalogue is old news.
        s.see_version("0.15.31");
        assert_eq!(
            (s.version.as_str(), s.new_after.as_str()),
            ("0.15.31", "0.15.31")
        );
        let mut tips = parse_catalogue(CATALOGUE).unwrap();
        assert!(tips.iter().all(|t| !s.is_new(t)));
        // An update to 0.15.33: what 0.15.32 and 0.15.33 brought is new.
        s.see_version("0.15.33");
        assert_eq!(s.new_after, "0.15.31");
        tips[0].since = "0.15.32".into();
        tips[1].since = "0.15.33".into();
        assert!(s.is_new(&tips[0]) && s.is_new(&tips[1]) && !s.is_new(&tips[2]));
        // The same version again changes nothing.
        s.see_version("0.15.33");
        assert_eq!(s.new_after, "0.15.31");
        // A generated key tip has no version: never "new".
        tips[2].since.clear();
        assert!(!s.is_new(&tips[2]));
    }

    #[test]
    fn new_tips_come_first_then_the_order_then_a_new_round() {
        let tips = parse_catalogue(CATALOGUE).unwrap();
        let mut s = State {
            version: "0.15.31".into(),
            new_after: "0.15.28".into(),
            ..Default::default()
        };
        let none = |_: &Tip| false;
        // 0.15.29 before 0.15.31, both before the old doctor tip.
        assert_eq!(
            pick(&tips, &s, Frequency::Daily, &none).unwrap().0.id,
            "reopen-closed"
        );
        s.shown.push("reopen-closed".into());
        assert_eq!(
            pick(&tips, &s, Frequency::Daily, &none).unwrap().0.id,
            "styles"
        );
        s.shown.push("styles".into());
        assert_eq!(pick(&tips, &s, Frequency::Updates, &none), None);
        assert_eq!(
            pick(&tips, &s, Frequency::Daily, &none).unwrap().0.id,
            "doctor"
        );
        s.shown.push("doctor".into());
        let (t, round) = pick(&tips, &s, Frequency::Daily, &none).unwrap();
        assert!(round && t.id == "reopen-closed");
        // A skipped tip (in use) is passed over.
        s.shown.clear();
        let used = |t: &Tip| t.id == "reopen-closed";
        assert_eq!(
            pick(&tips, &s, Frequency::Daily, &used).unwrap().0.id,
            "styles"
        );
    }

    #[test]
    fn signs_of_use() {
        assert_eq!(
            parse_sign("config:niruwm:bar.workspaces.style!=numbers"),
            Some(Sign::IsNot {
                file: "niruwm".into(),
                key: "bar.workspaces.style".into(),
                value: "numbers".into()
            })
        );
        assert_eq!(parse_sign("state:../x"), None);
        assert_eq!(parse_sign("other:x"), None);
        let doc: toml::Value = toml::from_str(
            "[bar.workspaces]\nstyle = \"retro\"\n[idle]\nscreensaver_timeout = 15\n",
        )
        .unwrap();
        let config = |f: &str| (f == "niruwm").then(|| doc.clone());
        let state = |p: &str| p == "nirubar/workspaces.toml";
        let holds = |s: &str| sign_holds(&parse_sign(s).unwrap(), &config, &state);
        assert!(holds("config:niruwm:bar.workspaces.style!=numbers"));
        assert!(!holds("config:niruwm:bar.workspaces.style!=retro"));
        assert!(holds("config:niruwm:bar.workspaces.style=retro"));
        assert!(holds("config:niruwm:idle.screensaver_timeout=15"));
        assert!(!holds("config:niruwm:bar.workspaces.show!=all"));
        assert!(!holds("config:nirulock:layout"));
        assert!(holds("state:nirubar/workspaces.toml"));
    }

    #[test]
    fn settings_and_their_defaults() {
        assert_eq!(parse_settings("").unwrap(), Settings::default());
        let s = parse_settings("[tips]\nenabled = false\nfrequency = \"weekly\"\n").unwrap();
        assert_eq!(s.enabled, Some(false));
        assert_eq!(s.frequency, Frequency::Weekly);
        assert!(parse_settings("[tips]\nfrequency = \"hourly\"\n").is_err());
        assert!(parse_settings("[tips]\ncolour = 1\n").is_err());
    }

    #[test]
    fn quiet_moments() {
        assert!(mode_allows("default") && mode_allows("evening") && mode_allows(""));
        for m in [
            "meeting", "focus", "strict", "studio", "present", "game", "custom1",
        ] {
            assert!(!mode_allows(m), "{m}");
        }
        assert!(!dnd_on("level=off\nheld=0\nboot=b\n", 10, "b"));
        assert!(dnd_on("level=on\nheld=0\nboot=b\n", 10, "b"));
        assert!(!dnd_on("level=on\nheld=0\nboot=a\n", 10, "b"));
        assert!(dnd_on("level=meeting\nheld=0\nboot=a\nuntil=20\n", 10, "b"));
        assert!(!dnd_on(
            "level=meeting\nheld=0\nboot=a\nuntil=20\n",
            20,
            "b"
        ));
        assert!(server_chassis("23\n") && !server_chassis("10") && !server_chassis("x"));
    }
}
