//! The desktop reloads by itself after a NIRUX update (NIRUWM 0.52).
//!
//! `nirux update` run inside the session restarts NIRUWM in place at once.
//! Run without the session's display (over SSH, from a pending rollout, by
//! the nightly update helper) it cannot, so it leaves a marker instead:
//! `~/.local/share/nirux/reload-pending`, with lines `version X` and
//! `written UNIX-SECONDS`. The session applies it at a safe moment, set in
//! `~/.config/nirux/update.toml`:
//!
//! ```toml
//! [update]
//! auto_reload = "unlock"         # unlock (default), idle or off
//! auto_reload_idle_minutes = 10  # idle: minutes without input, 1 to 240
//! ```
//!
//! - `unlock`: a few seconds after the next unlock (NIRUWM tells
//!   `niructl auto-reload --trigger unlock`);
//! - `idle`: after the next unlock, and also after that many minutes without
//!   input while the screen is unlocked;
//! - `off`: never by itself; `niructl auto-reload status` shows what waits.
//!
//! Never while the screen is locked, a fullscreen window is shown, the
//! desktop is in a mode other than the default or evening one (meeting, also
//! the automatic one, focus, strict, studio, presenting, game), studio mode
//! or a presentation holds the screen awake, REAPER runs or NIRUCLIP or OBS
//! records. Then it waits for the next unlock (or idle time).
//!
//! The reload is `niructl restart-wm`: every window, workspace and layout
//! stays. A marker written before the running NIRUWM started is stale (that
//! session already runs the new programs) and is removed. The marker is
//! taken (renamed) before the restart, so a reload never runs twice.
//!
//! This file is shared by NIRUWM (the triggers) and niructl (the decision
//! and the reload); everything here except the file helpers is pure.

#![allow(dead_code)] // each binary uses its own part

use std::path::PathBuf;

/// Default minutes of no input before an `idle` reload.
pub const IDLE_MINUTES: u32 = 10;
/// Accepted `auto_reload_idle_minutes`.
pub const IDLE_RANGE: std::ops::RangeInclusive<u32> = 1..=240;

/// `auto_reload` in `[update]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Unlock,
    Idle,
    Off,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "unlock" => Some(Mode::Unlock),
            "idle" => Some(Mode::Idle),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Unlock => "unlock",
            Mode::Idle => "idle",
            Mode::Off => "off",
        }
    }
}

/// The settings from `~/.config/nirux/update.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub mode: Mode,
    pub idle_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Unlock,
            idle_minutes: IDLE_MINUTES,
        }
    }
}

/// Parse the file's text. A missing, unknown or out-of-range value keeps its
/// default, so a typo never turns the reload off or makes it run at once;
/// the problems come back as notes for `niructl auto-reload status`.
pub fn parse_settings(text: &str) -> (Settings, Vec<String>) {
    let mut s = Settings::default();
    let mut notes = Vec::new();
    let doc: toml::Value = match text.parse() {
        Ok(v) => v,
        Err(e) => {
            notes.push(format!(
                "update.toml is not valid TOML ({e}); using the defaults"
            ));
            return (s, notes);
        }
    };
    let Some(update) = doc.get("update") else {
        return (s, notes);
    };
    if let Some(v) = update.get("auto_reload") {
        match v.as_str().and_then(Mode::parse) {
            Some(m) => s.mode = m,
            None => notes.push(format!(
                "update.auto_reload must be unlock, idle or off, not {v}; using unlock"
            )),
        }
    }
    if let Some(v) = update.get("auto_reload_idle_minutes") {
        match v.as_integer() {
            Some(n) if n >= 0 && IDLE_RANGE.contains(&(n as u32)) && n <= i64::from(u32::MAX) => {
                s.idle_minutes = n as u32
            }
            _ => notes.push(format!(
                "update.auto_reload_idle_minutes must be {} to {}, not {v}; using {IDLE_MINUTES}",
                IDLE_RANGE.start(),
                IDLE_RANGE.end()
            )),
        }
    }
    (s, notes)
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// `~/.config/nirux/update.toml` (`$XDG_CONFIG_HOME`).
pub fn settings_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
        .join("nirux/update.toml")
}

/// The settings now (defaults when the file is missing).
pub fn load_settings() -> (Settings, Vec<String>) {
    match std::fs::read_to_string(settings_path()) {
        Ok(text) => parse_settings(&text),
        Err(_) => (Settings::default(), Vec::new()),
    }
}

/// The marker `nirux update` writes: `$NIRUX_RELOAD_MARKER`, or
/// `~/.local/share/nirux/reload-pending` (NIRUX's state folder).
pub fn marker_path() -> PathBuf {
    std::env::var_os("NIRUX_RELOAD_MARKER")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/share/nirux/reload-pending"))
}

/// Beside the marker: the claimed marker while a reload runs.
pub fn running_path() -> PathBuf {
    marker_path().with_file_name("reload-running")
}

/// Beside the marker: what the last reload did (for status).
pub fn last_path() -> PathBuf {
    marker_path().with_file_name("reload-last")
}

/// Whether a reload is waiting (one stat).
pub fn pending() -> bool {
    marker_path().is_file()
}

/// A marker's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    /// The NIRUX version installed (may be empty).
    pub version: String,
    /// When it was written, in UNIX seconds.
    pub written: u64,
}

/// Parse a marker; `mtime` (UNIX seconds) stands in for a missing `written`.
pub fn parse_marker(text: &str, mtime: u64) -> Marker {
    let mut m = Marker {
        version: String::new(),
        written: mtime,
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("version ") {
            let v = v.trim();
            if !v.is_empty()
                && v.len() <= 32
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
            {
                m.version = v.to_string();
            }
        } else if let Some(t) = line.strip_prefix("written ") {
            if let Ok(t) = t.trim().parse() {
                m.written = t;
            }
        }
    }
    m
}

/// What sets the reload off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The screen was just unlocked (also `niructl tip --auto`, which an
    /// older NIRUWM runs after each unlock and at login).
    Unlock,
    /// No input for `auto_reload_idle_minutes`.
    Idle,
}

impl Trigger {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "unlock" => Some(Trigger::Unlock),
            "idle" => Some(Trigger::Idle),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// No marker.
    Nothing,
    /// Written before the running manager started: remove it.
    Stale,
    /// Not now; the reason.
    Wait(String),
    /// Reload now.
    Run,
}

/// The decision. `wm_started` is when the running NIRUWM process started
/// (UNIX seconds), when known; `blockers` are the reasons the moment is not
/// safe (see [`desktop_blockers`] and [`process_blockers`]).
pub fn decide(
    settings: Settings,
    trigger: Trigger,
    marker: Option<&Marker>,
    wm_started: Option<u64>,
    blockers: &[String],
) -> Decision {
    let Some(m) = marker else {
        return Decision::Nothing;
    };
    if wm_started.is_some_and(|start| m.written < start) {
        return Decision::Stale;
    }
    match (settings.mode, trigger) {
        (Mode::Off, _) => return Decision::Wait("auto_reload = off".into()),
        (Mode::Unlock, Trigger::Idle) => {
            return Decision::Wait("auto_reload = unlock: waiting for the next unlock".into())
        }
        _ => {}
    }
    if !blockers.is_empty() {
        return Decision::Wait(blockers.join(", "));
    }
    Decision::Run
}

/// Desktop modes a reload may interrupt (the tips' rule): the default and
/// the evening mode; meeting, focus, strict, studio, presenting and game
/// mean the user is busy.
pub fn mode_allows(mode: &str) -> bool {
    matches!(mode.trim(), "" | "default" | "normal" | "clear" | "evening")
}

/// Reasons from NIRUWM's published state (`_NIRUWM_STATE` JSON): the
/// desktop mode, and a fullscreen window on a shown workspace.
pub fn desktop_blockers(state: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let mode = state["mode"]["active"].as_str().unwrap_or("");
    if !mode_allows(mode) {
        out.push(format!("the desktop is in {mode} mode"));
    }
    let shown: Vec<(serde_json::Value, serde_json::Value, i64)> = state["monitors"]
        .as_array()
        .map(|ms| {
            ms.iter()
                .map(|m| {
                    (
                        m["index"].clone(),
                        m["name"].clone(),
                        m["workspace"].as_i64().unwrap_or(0),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let fullscreen = state["windows"].as_array().is_some_and(|ws| {
        ws.iter().any(|w| {
            w["fullscreen"].as_bool() == Some(true)
                && shown.iter().any(|(index, name, ws)| {
                    (w["monitor"] == *index || w["monitor"] == *name)
                        && w["workspace"].as_i64() == Some(*ws)
                })
        })
    });
    if fullscreen {
        out.push("a fullscreen window is shown".into());
    }
    out
}

/// Reasons from the running programs (process names, `comm`): REAPER
/// (never during a recording, and REAPER cannot say whether it records),
/// a screen recording by NIRUCLIP or OBS.
pub fn process_blockers<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let why = match name.trim() {
            "reaper" | "REAPER" => "REAPER is running",
            "niruclip" => "NIRUCLIP is recording",
            "obs" => "OBS is running",
            _ => continue,
        };
        if !out.iter().any(|o| o == why) {
            out.push(why.to_string());
        }
    }
    out
}

/// Whether a manager named NAME ("NIRUWM 0.51.2") is older than 0.52, the
/// first that starts the reload itself.
pub fn older_than_hook(name: &str) -> bool {
    let Some(v) = name.trim().strip_prefix("NIRUWM ") else {
        return false;
    };
    let mut parts = v.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    major == 0 && minor < 52
}

/// The notification after a reload: summary and body.
pub fn notice(version: &str, ok: bool, why: &str) -> (String, String) {
    let summary = if version.is_empty() {
        "NIRUX updated".to_string()
    } else {
        format!("NIRUX updated to {version}")
    };
    if ok {
        (
            format!("{summary}: desktop reloaded"),
            "Open windows, workspaces and layouts are kept.".into(),
        )
    } else {
        (
            summary,
            format!(
                "The desktop could not reload by itself ({why}). Run niructl restart-wm, or log out and back in."
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(written: u64) -> Marker {
        Marker {
            version: "0.15.44".into(),
            written,
        }
    }

    #[test]
    fn settings_default_and_parse() {
        assert_eq!(
            parse_settings("").0,
            Settings {
                mode: Mode::Unlock,
                idle_minutes: 10
            }
        );
        let (s, notes) =
            parse_settings("[update]\nauto_reload = \"idle\"\nauto_reload_idle_minutes = 3\n");
        assert_eq!((s.mode, s.idle_minutes, notes.len()), (Mode::Idle, 3, 0));
        let (s, _) = parse_settings("[update]\nauto_reload = \"off\"\n");
        assert_eq!(s.mode, Mode::Off);
    }

    #[test]
    fn a_bad_value_keeps_the_default_and_says_so() {
        let (s, notes) =
            parse_settings("[update]\nauto_reload = \"sometimes\"\nauto_reload_idle_minutes = 0\n");
        assert_eq!(s, Settings::default());
        assert_eq!(notes.len(), 2, "{notes:?}");
        let (s, notes) = parse_settings("[update]\nauto_reload_idle_minutes = 241\n");
        assert_eq!((s.idle_minutes, notes.len()), (10, 1));
        let (s, notes) = parse_settings("not toml [");
        assert_eq!((s, notes.len()), (Settings::default(), 1));
    }

    #[test]
    fn marker_lines() {
        assert_eq!(
            parse_marker("version 0.15.44\nwritten 1700000000\n", 5),
            marker(1_700_000_000)
        );
        // No written line: the file's time. A strange version is dropped.
        let m = parse_marker("version 0.1; rm -rf\n", 42);
        assert_eq!((m.version.as_str(), m.written), ("", 42));
    }

    #[test]
    fn nothing_without_a_marker() {
        let s = Settings::default();
        assert_eq!(
            decide(s, Trigger::Unlock, None, Some(10), &[]),
            Decision::Nothing
        );
    }

    #[test]
    fn a_marker_older_than_the_manager_is_stale() {
        let s = Settings::default();
        let m = marker(100);
        assert_eq!(
            decide(s, Trigger::Unlock, Some(&m), Some(101), &[]),
            Decision::Stale
        );
        // Written after the manager started (an update over SSH): runs.
        assert_eq!(
            decide(s, Trigger::Unlock, Some(&m), Some(100), &[]),
            Decision::Run
        );
        assert_eq!(
            decide(s, Trigger::Unlock, Some(&m), None, &[]),
            Decision::Run
        );
    }

    #[test]
    fn the_mode_decides_which_trigger_counts() {
        let m = marker(100);
        let unlock = Settings::default();
        let idle = Settings {
            mode: Mode::Idle,
            ..unlock
        };
        let off = Settings {
            mode: Mode::Off,
            ..unlock
        };
        assert_eq!(
            decide(unlock, Trigger::Unlock, Some(&m), Some(50), &[]),
            Decision::Run
        );
        assert!(matches!(
            decide(unlock, Trigger::Idle, Some(&m), Some(50), &[]),
            Decision::Wait(_)
        ));
        assert_eq!(
            decide(idle, Trigger::Idle, Some(&m), Some(50), &[]),
            Decision::Run
        );
        assert_eq!(
            decide(idle, Trigger::Unlock, Some(&m), Some(50), &[]),
            Decision::Run
        );
        for t in [Trigger::Unlock, Trigger::Idle] {
            assert_eq!(
                decide(off, t, Some(&m), Some(50), &[]),
                Decision::Wait("auto_reload = off".into())
            );
        }
        // Off still clears a stale marker.
        assert_eq!(
            decide(off, Trigger::Unlock, Some(&m), Some(150), &[]),
            Decision::Stale
        );
    }

    #[test]
    fn a_blocker_makes_it_wait() {
        let m = marker(100);
        let why = vec!["REAPER is running".to_string(), "x".into()];
        assert_eq!(
            decide(Settings::default(), Trigger::Unlock, Some(&m), None, &why),
            Decision::Wait("REAPER is running, x".into())
        );
    }

    #[test]
    fn modes_and_fullscreen_block() {
        let state = serde_json::json!({
            "mode": {"active": "default"},
            "monitors": [{"index": 0, "name": "eDP-1", "workspace": 2}],
            "windows": [
                {"monitor": 0, "workspace": 1, "fullscreen": true},
                {"monitor": 0, "workspace": 2, "fullscreen": false}
            ]
        });
        assert!(
            desktop_blockers(&state).is_empty(),
            "fullscreen on a hidden workspace"
        );
        let mut busy = state.clone();
        busy["windows"][1]["fullscreen"] = true.into();
        busy["mode"]["active"] = "meeting".into();
        assert_eq!(
            desktop_blockers(&busy),
            vec![
                "the desktop is in meeting mode".to_string(),
                "a fullscreen window is shown".into()
            ]
        );
        for m in ["focus", "strict", "studio", "present", "game", "meeting"] {
            assert!(!mode_allows(m), "{m}");
        }
        for m in ["", "default", "evening"] {
            assert!(mode_allows(m), "{m}");
        }
        // A monitor given by name, as older managers wrote it.
        let named = serde_json::json!({
            "monitors": [{"index": 0, "name": "HDMI-1", "workspace": 1}],
            "windows": [{"monitor": "HDMI-1", "workspace": 1, "fullscreen": true}]
        });
        assert_eq!(desktop_blockers(&named).len(), 1);
    }

    #[test]
    fn programs_that_block() {
        assert_eq!(
            process_blockers(["bash", "reaper", "reaper", "niruclip", "obs"]),
            vec![
                "REAPER is running".to_string(),
                "NIRUCLIP is recording".into(),
                "OBS is running".into()
            ]
        );
        assert!(process_blockers(["niruwm", "nirubar", "firefox"]).is_empty());
    }

    #[test]
    fn only_an_older_manager_needs_the_tip_hook() {
        assert!(older_than_hook("NIRUWM 0.51.2"));
        assert!(older_than_hook("NIRUWM 0.23.0"));
        assert!(!older_than_hook("NIRUWM 0.52.0"));
        assert!(!older_than_hook("NIRUWM 1.0.0"));
        assert!(!older_than_hook("dwm"));
    }

    #[test]
    fn notices() {
        assert_eq!(
            notice("0.15.44", true, "").0,
            "NIRUX updated to 0.15.44: desktop reloaded"
        );
        let (s, b) = notice("", false, "no answer");
        assert_eq!(s, "NIRUX updated");
        assert!(b.contains("niructl restart-wm") && b.contains("no answer"));
    }
}
