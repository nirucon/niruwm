//! Automatic meeting mode (`[modes.auto_meeting]`, NIRUWM 0.51): while a
//! call app captures the microphone or a camera, meeting mode is on; when
//! the call has ended, the choice before it comes back.
//!
//! Nothing here polls or opens PipeWire. NIRUBAR already reads the graph
//! for its privacy dot (one `pw-dump --monitor` for all bars) and publishes
//! what it sees in the root property `_NIRUBAR_AUDIO`; the manager hears
//! that property change (PropertyNotify) and runs [`Machine`] only then and
//! at its own debounce deadlines.
//!
//! Only call apps count, matched on the app's name and program
//! ([`Matcher`]); DAWs, Wine, JACK clients and recorders never do, so
//! recording in REAPER is not a meeting. The state machine never fights the
//! user: from meeting, strict, studio, present or game it does nothing, and
//! a mode chosen during the call wins and stays after it.

use crate::config::AutoMeetingConfig;
use crate::desktop_mode::Manual;
use std::time::{Duration, Instant};

/// The root property NIRUBAR's PipeWire reader publishes (`share.rs`).
pub const PROPERTY: &str = "_NIRUBAR_AUDIO";

/// Modes a call leaves alone.
pub const KEEPS: &[&str] = &["meeting", "strict", "studio", "present", "game"];

/// Lower case words of an app's name or program: `ZOOM VoiceEngine` is
/// `zoom voiceengine`, `teams-for-linux` is `teams for linux`.
fn words(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether ENTRY (one or more words) is a whole-word part of NAME.
fn has(name: &str, entry: &str) -> bool {
    let name = words(name);
    let entry = words(entry);
    !entry.is_empty() && format!(" {name} ").contains(&format!(" {entry} "))
}

/// Tells a call app from everything else.
pub struct Matcher<'a> {
    apps: &'a [String],
    ignore: &'a [String],
}

impl<'a> Matcher<'a> {
    pub fn new(cfg: &'a AutoMeetingConfig) -> Self {
        Self {
            apps: &cfg.apps,
            ignore: &cfg.ignore,
        }
    }

    /// Whether an app with these names is a call app. `ignore` wins.
    pub fn is_call(&self, names: &[&str]) -> bool {
        let names: Vec<&str> = names.iter().copied().filter(|n| !n.is_empty()).collect();
        if names.iter().any(|n| self.ignore.iter().any(|i| has(n, i))) {
            return false;
        }
        names.iter().any(|n| self.apps.iter().any(|a| has(n, a)))
    }

    /// The call apps in a `_NIRUBAR_AUDIO` snapshot. A bar before NIRUBAR
    /// 0.46 publishes only names (`microphone`, `camera`): they are matched
    /// the same way.
    pub fn calls(&self, snapshot: &str) -> Vec<String> {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(snapshot) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        let field = |c: &serde_json::Value, k: &str| -> String {
            c.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        };
        if let Some(list) = v.get("captures").and_then(|c| c.as_array()) {
            for c in list {
                let (app, binary) = (field(c, "app"), field(c, "binary"));
                if self.is_call(&[&app, &binary]) {
                    out.push(if app.is_empty() { binary } else { app });
                }
            }
        } else {
            for key in ["microphone", "camera"] {
                for name in v
                    .get(key)
                    .and_then(|l| l.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|n| n.as_str())
                {
                    if self.is_call(&[name]) {
                        out.push(name.to_string());
                    }
                }
            }
        }
        out.sort_by_key(|n| n.to_lowercase());
        out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        out
    }
}

/// Where the machine is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No call.
    Idle,
    /// A call since then; meeting mode once it lasted `start`.
    Starting(Instant),
    /// Meeting mode is on because of the call.
    Active,
    /// The call ended then; the mode before comes back after `end`.
    Ending(Instant),
    /// A call this machine leaves alone (the user was in a mode it keeps,
    /// or chose a mode during the call). `Some`: no call since then; the
    /// machine is idle again after `end`.
    Passive(Option<Instant>),
}

/// What the manager has to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    None,
    /// Turn meeting mode on, keeping the choice before it.
    Enter,
    /// Put the choice before the call back.
    Leave,
}

/// What the manager knows when it asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub at: Instant,
    /// A call app captures the microphone or a camera (and the feature is
    /// on).
    pub call: bool,
    /// The mode in effect is one a call may replace.
    pub may_enter: bool,
    /// The manual choice is still the meeting this machine turned on.
    pub ours: bool,
}

pub struct Machine {
    pub phase: Phase,
    pub start: Duration,
    pub end: Duration,
}

impl Machine {
    pub fn new(cfg: &AutoMeetingConfig) -> Self {
        Self {
            phase: Phase::Idle,
            start: Duration::from_secs(u64::from(cfg.start_seconds)),
            end: Duration::from_secs(u64::from(cfg.end_seconds)),
        }
    }

    pub fn configure(&mut self, cfg: &AutoMeetingConfig) {
        self.start = Duration::from_secs(u64::from(cfg.start_seconds));
        self.end = Duration::from_secs(u64::from(cfg.end_seconds));
    }

    /// The next deadline, for the event loop's wake.
    pub fn due(&self) -> Option<Instant> {
        match self.phase {
            Phase::Starting(t) => Some(t + self.start),
            Phase::Ending(t) | Phase::Passive(Some(t)) => Some(t + self.end),
            _ => None,
        }
    }

    pub fn step(&mut self, n: Now) -> Step {
        // The user chose another mode while meeting mode was ours: it is
        // theirs now, and nothing is put back.
        if matches!(self.phase, Phase::Active | Phase::Ending(_)) && !n.ours {
            self.phase = if n.call {
                Phase::Passive(None)
            } else {
                Phase::Idle
            };
            return Step::None;
        }
        match self.phase {
            Phase::Idle if n.call => {
                self.phase = Phase::Starting(n.at);
                self.step(n)
            }
            Phase::Idle => Step::None,
            Phase::Starting(_) if !n.call => {
                self.phase = Phase::Idle;
                Step::None
            }
            Phase::Starting(t) if n.at >= t + self.start => {
                if n.may_enter {
                    self.phase = Phase::Active;
                    Step::Enter
                } else {
                    self.phase = Phase::Passive(None);
                    Step::None
                }
            }
            Phase::Starting(_) => Step::None,
            Phase::Active if !n.call => {
                self.phase = Phase::Ending(n.at);
                self.step(n)
            }
            Phase::Active => Step::None,
            Phase::Ending(_) if n.call => {
                self.phase = Phase::Active;
                Step::None
            }
            Phase::Ending(t) if n.at >= t + self.end => {
                self.phase = Phase::Idle;
                Step::Leave
            }
            Phase::Ending(_) => Step::None,
            Phase::Passive(_) if n.call => {
                self.phase = Phase::Passive(None);
                Step::None
            }
            Phase::Passive(None) => {
                self.phase = Phase::Passive(Some(n.at));
                self.step(n)
            }
            Phase::Passive(Some(t)) if n.at >= t + self.end => {
                self.phase = Phase::Idle;
                Step::None
            }
            Phase::Passive(Some(_)) => Step::None,
        }
    }
}

/// The choice before the call, kept in `~/.local/state/niruwm/auto-meeting`
/// so a restart in place and a new login can put it back.
pub fn saved_file() -> std::path::PathBuf {
    crate::desktop_mode::state_file().with_file_name("auto-meeting")
}

/// `prev` as the file holds it: empty for the default mode.
pub fn format_saved(prev: Option<&Manual>) -> String {
    let mut out = String::from("version=1\n");
    if let Some(m) = prev {
        for line in m.format().lines().filter(|l| !l.starts_with("version=")) {
            out.push_str("prev_");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// `None`: no file (no meeting of ours); `Some(None)`: the default mode was
/// before it.
pub fn parse_saved(text: &str) -> Option<Option<Manual>> {
    if !text.lines().any(|l| l.trim() == "version=1") {
        return None;
    }
    let inner: String = text
        .lines()
        .filter_map(|l| l.strip_prefix("prev_"))
        .map(|l| format!("{l}\n"))
        .collect();
    Some(Manual::parse(&format!("version=1\n{inner}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> AutoMeetingConfig {
        AutoMeetingConfig {
            start_seconds: 8,
            end_seconds: 45,
            ..AutoMeetingConfig::default()
        }
    }

    #[test]
    fn call_apps_count_and_daws_never_do() {
        let c = cfg();
        let m = Matcher::new(&c);
        for call in [
            &["Chromium", "helium"][..],
            &["Google Chrome", "chrome"],
            &["Firefox", "firefox"],
            &["ZOOM VoiceEngine", "zoom"],
            &["Microsoft Teams", "teams-for-linux"],
            &["WEBRTC VoiceEngine", "Discord"],
            &["Slack", "slack"],
            &["", "signal-desktop"],
        ] {
            assert!(m.is_call(call), "{call:?} is a call app");
        }
        for daw in [
            &["REAPER", "reaper"][..],
            &["Ardour", "ardour-8.4"],
            &["Bitwig Studio", "BitwigStudio"],
            &["Audacity", "audacity"],
            &["nirudamb", "nirudamb"],
            &["NIRUDICTATE", "nirudictate"],
            &["PipeWire ALSA [jackd]", "jackd"],
            &["REAPER", "wine64-preloader"],
            &["pw-cat", "pw-cat"],
            &["Carla", "carla"],
            &["OBS Studio", "obs"],
            // A DAW in a browser's process name is still a DAW.
            &["Chromium", "reaper"],
        ] {
            assert!(!m.is_call(daw), "{daw:?} is not a call");
        }
        // Whole words only: an app called "Knowledge" is not Edge, "zoomer" not zoom.
        assert!(!m.is_call(&["zoomer"]));
        assert!(!m.is_call(&["Knowledge base"]));
    }

    #[test]
    fn snapshots_name_the_calls_with_and_without_captures() {
        let c = cfg();
        let m = Matcher::new(&c);
        let new = r#"{"microphone":["Chromium","REAPER"],"camera":[],"audio_known":true,
            "captures":[{"kind":"microphone","app":"Chromium","binary":"helium"},
                        {"kind":"microphone","app":"REAPER","binary":"reaper"}]}"#;
        assert_eq!(m.calls(new), vec!["Chromium".to_string()]);
        let daw_only = r#"{"microphone":["REAPER"],"captures":[{"kind":"microphone","app":"REAPER","binary":"reaper"}]}"#;
        assert!(m.calls(daw_only).is_empty());
        // A bar before 0.46: names only.
        let old = r#"{"microphone":["Firefox"],"camera":["zoom"]}"#;
        assert_eq!(
            m.calls(old),
            vec!["Firefox".to_string(), "zoom".to_string()]
        );
        assert!(m.calls("not json").is_empty());
        assert!(m.calls("{}").is_empty());
        // A custom list replaces the built-in one.
        let mine = AutoMeetingConfig {
            apps: vec!["mumble".into()],
            ..cfg()
        };
        let m = Matcher::new(&mine);
        assert!(m.calls(new).is_empty());
    }

    struct Run {
        m: Machine,
        t0: Instant,
    }

    impl Run {
        fn new() -> Self {
            Self {
                m: Machine::new(&cfg()),
                t0: Instant::now(),
            }
        }
        fn at(&mut self, secs: u64, call: bool, may_enter: bool, ours: bool) -> Step {
            self.m.step(Now {
                at: self.t0 + Duration::from_secs(secs),
                call,
                may_enter,
                ours,
            })
        }
    }

    #[test]
    fn a_call_turns_meeting_on_after_the_start_delay_and_off_after_the_end_delay() {
        let mut r = Run::new();
        assert_eq!(r.at(0, true, true, false), Step::None);
        assert_eq!(r.m.due(), Some(r.t0 + Duration::from_secs(8)));
        assert_eq!(r.at(7, true, true, false), Step::None);
        assert_eq!(r.at(8, true, true, false), Step::Enter);
        assert_eq!(r.m.phase, Phase::Active);
        assert_eq!(r.at(60, true, false, true), Step::None);
        // The call ends; a short gap (rejoining) keeps the meeting.
        assert_eq!(r.at(100, false, false, true), Step::None);
        assert_eq!(r.at(120, true, false, true), Step::None);
        assert_eq!(r.m.phase, Phase::Active);
        assert_eq!(r.at(200, false, false, true), Step::None);
        assert_eq!(r.m.due(), Some(r.t0 + Duration::from_secs(245)));
        assert_eq!(r.at(244, false, false, true), Step::None);
        assert_eq!(r.at(245, false, false, true), Step::Leave);
        assert_eq!(r.m.phase, Phase::Idle);
        assert_eq!(r.m.due(), None);
    }

    #[test]
    fn a_short_capture_is_not_a_call() {
        let mut r = Run::new();
        r.at(0, true, true, false);
        assert_eq!(r.at(5, false, true, false), Step::None);
        assert_eq!(r.m.phase, Phase::Idle);
        assert_eq!(r.at(20, false, true, false), Step::None);
    }

    #[test]
    fn a_kept_mode_is_left_alone_for_the_whole_call() {
        // Strict, studio, meeting ...: may_enter is false.
        let mut r = Run::new();
        r.at(0, true, false, false);
        assert_eq!(r.at(8, true, false, false), Step::None);
        assert_eq!(r.m.phase, Phase::Passive(None));
        // Leaving strict during the call does not start meeting mode.
        assert_eq!(r.at(30, true, true, false), Step::None);
        // The call ends and stays ended: idle again, nothing put back.
        assert_eq!(r.at(40, false, true, false), Step::None);
        assert_eq!(r.at(84, false, true, false), Step::None);
        assert_eq!(r.at(85, false, true, false), Step::None);
        assert_eq!(r.m.phase, Phase::Idle);
        // The next call is a new one.
        r.at(100, true, true, false);
        assert_eq!(r.at(108, true, true, false), Step::Enter);
    }

    #[test]
    fn a_mode_chosen_during_the_call_wins_and_stays() {
        let mut r = Run::new();
        r.at(0, true, true, false);
        assert_eq!(r.at(8, true, true, false), Step::Enter);
        // The user picks focus: not ours any more.
        assert_eq!(r.at(30, true, false, false), Step::None);
        assert_eq!(r.m.phase, Phase::Passive(None));
        // The call ends: nothing is put back.
        assert_eq!(r.at(40, false, true, false), Step::None);
        assert_eq!(r.at(100, false, true, false), Step::None);
        assert_eq!(r.m.phase, Phase::Idle);
        // A change while ending: also theirs.
        let mut r = Run::new();
        r.at(0, true, true, false);
        r.at(8, true, true, false);
        assert_eq!(r.at(20, false, true, true), Step::None);
        assert_eq!(r.at(30, false, true, false), Step::None);
        assert_eq!(r.m.phase, Phase::Idle);
        assert_eq!(r.at(100, false, true, false), Step::None);
    }

    #[test]
    fn a_daw_capture_never_starts_anything() {
        let c = cfg();
        let matcher = Matcher::new(&c);
        let snapshot = r#"{"captures":[{"kind":"microphone","app":"REAPER","binary":"reaper"},
            {"kind":"microphone","app":"Ardour","binary":"ardour"}]}"#;
        let call = !matcher.calls(snapshot).is_empty();
        let mut r = Run::new();
        for s in 0..200 {
            assert_eq!(r.at(s, call, true, false), Step::None);
        }
        assert_eq!(r.m.phase, Phase::Idle);
    }

    #[test]
    fn the_choice_before_the_call_round_trips() {
        let focus = Manual {
            name: "focus".into(),
            until: Some(1_800_000_000),
            since: 1_799_000_000,
            ..Manual::default()
        };
        assert_eq!(parse_saved(&format_saved(Some(&focus))), Some(Some(focus)));
        assert_eq!(parse_saved(&format_saved(None)), Some(None));
        assert_eq!(parse_saved(""), None);
    }
}
