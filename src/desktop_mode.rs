//! Desktop modes (NIRUWM 0.43): one engine for normal, focus, meeting,
//! present, studio and game.
//!
//! NIRUWM owns the choice. `niructl mode set NAME [--minutes N]` asks it
//! (through `niructl do desktop_mode ...`); the manager keeps one manual
//! choice with an optional end time in the root property
//! `_NIRUWM_DESKTOP_MODE`, so a restart in place or a crash keeps it.
//!
//! Studio and present keep the code they had: `niructl studio` and
//! `niructl present` still change DND, the power profile, the compositor
//! and the bar, and remember what to put back. Choosing studio or present
//! runs them; turning them on or off directly is seen through their root
//! properties and becomes the manual choice (or ends it), so the engine and
//! the old commands never disagree. Studio turned on by a DAW window
//! (`[studio] auto_enable`) is an automatic layer above the manual choice.
//!
//! Focus, meeting and game have their effects applied by `niructl mode
//! apply`, which the manager starts after every change. It changes DND, the
//! power profile and the idle inhibition only while no other layer owns
//! them, records what it changed in `_NIRUWM_MODE_SAVED`, and puts back only
//! what it changed and nobody changed since. Priority: automatic studio
//! first, then the manual choice, then automatic presenting (NIRUPRES).

/// Root property: the manual choice, `name=focus\nuntil=1700000000\n`.
pub const STATE: &str = "_NIRUWM_DESKTOP_MODE";
/// Root property: what `niructl mode apply` changed and how to undo it.
pub const SAVED: &str = "_NIRUWM_MODE_SAVED";
/// The value of `_NIRU_IDLE_INHIBIT` while a mode keeps the screen awake.
pub const IDLE_HOLDER: &str = "mode";

/// One mode as every mode UI shows it (`niructl mode list --json`).
pub struct ModeInfo {
    pub name: &'static str,
    pub label: &'static str,
    /// The old glyph: one Font Awesome 4 glyph (every Nerd Font has it), for
    /// a computer without Nirufont.
    pub icon: &'static str,
    /// The Nirufont icon (`mode-focus` ...); Solid at + 0x8000 for the active
    /// mode.
    pub nirufont: char,
    pub description: &'static str,
    /// Whether a time limit makes sense (`--minutes`).
    pub takes_minutes: bool,
}

pub const MODES: &[ModeInfo] = &[
    ModeInfo {
        name: "normal",
        label: "Normal",
        icon: "\u{f017}", // fa-clock-o
        nirufont: nirufont_icons::MODE_NORMAL,
        description: "No mode: notifications, power and the screen saver as set",
        takes_minutes: false,
    },
    ModeInfo {
        name: "focus",
        label: "Focus",
        icon: "\u{f05b}", // fa-crosshairs
        nirufont: nirufont_icons::MODE_FOCUS,
        description: "Do Not Disturb, optionally for a time",
        takes_minutes: true,
    },
    ModeInfo {
        name: "meeting",
        label: "Meeting",
        icon: "\u{f0c0}", // fa-users
        nirufont: nirufont_icons::MODE_MEETING,
        description: "Microphone and camera check, Do Not Disturb, private bar modules hidden, screen kept awake",
        takes_minutes: true,
    },
    ModeInfo {
        name: "present",
        label: "Present",
        icon: "\u{f108}", // fa-desktop
        nirufont: nirufont_icons::MODE_PRESENT,
        description: "Presenting: Do Not Disturb, private bar modules hidden, screen kept awake",
        takes_minutes: true,
    },
    ModeInfo {
        name: "studio",
        label: "Studio",
        icon: "\u{f025}", // fa-headphones
        nirufont: nirufont_icons::MODE_STUDIO,
        description: "Studio: no screen saver, lock or popups; compositor off; performance; PipeWire buffer. On by itself while a DAW is open",
        takes_minutes: false,
    },
    ModeInfo {
        name: "game",
        label: "Game",
        icon: "\u{f11b}", // fa-gamepad
        nirufont: nirufont_icons::MODE_GAME,
        description: "Performance power profile, Do Not Disturb, screen kept awake",
        takes_minutes: true,
    },
];

impl ModeInfo {
    /// Nirufont's name for the mode's icon (`mode-focus` ...).
    #[allow(dead_code)] // read by niructl
    pub fn icon_name(&self) -> &'static str {
        nirufont_icons::name_of(self.nirufont).unwrap_or("mode-normal")
    }
}

pub fn info(name: &str) -> Option<&'static ModeInfo> {
    MODES.iter().find(|m| m.name == name)
}

/// The names, in menu order.
pub fn names() -> Vec<&'static str> {
    MODES.iter().map(|m| m.name).collect()
}

/// The manual choice as `_NIRUWM_DESKTOP_MODE` holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manual {
    pub name: String,
    /// Unix seconds when it ends by itself.
    pub until: Option<u64>,
    pub since: u64,
}

impl Manual {
    pub fn format(&self) -> String {
        let mut out = format!("version=1\nname={}\nsince={}\n", self.name, self.since);
        if let Some(u) = self.until {
            out.push_str(&format!("until={u}\n"));
        }
        out
    }

    /// `None` for an empty or foreign value, or the normal mode.
    pub fn parse(text: &str) -> Option<Self> {
        let mut m = Manual::default();
        let mut version = false;
        for line in text.lines() {
            match line.split_once('=') {
                Some(("version", v)) => version = v == "1",
                Some(("name", v)) => m.name = v.trim().to_string(),
                Some(("until", v)) => m.until = v.trim().parse().ok(),
                Some(("since", v)) => m.since = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        (version && info(&m.name).is_some() && m.name != "normal").then_some(m)
    }
}

/// The layers in effect: the automatic ones and the manual choice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layers {
    pub manual: Option<String>,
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
        return (m.clone(), "manual".into());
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
    ("normal".into(), "manual".into())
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
    out.retain(|n| n != "normal" || l.manual.is_none());
    if out.len() > 1 {
        out.retain(|n| n != "normal");
    }
    out
}

/// What the effects of `niructl mode apply` want for the manual choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wants {
    pub dnd: bool,
    pub idle: bool,
    pub performance: bool,
}

pub fn wants(manual: Option<&str>, presenting: bool) -> Wants {
    let m = manual.unwrap_or("normal");
    Wants {
        dnd: matches!(m, "focus" | "meeting" | "game"),
        // Presenting (by hand or NIRUPRES) keeps the screen awake as the
        // presentation mode of NIRUWM 0.42 did.
        idle: matches!(m, "meeting" | "game" | "present") || presenting,
        performance: m == "game",
    }
}

/// What `niructl mode apply` changed: put back only these.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owned {
    /// DND was off and the mode turned it on.
    pub dnd: bool,
    /// The idle inhibition was set by the mode.
    pub idle: bool,
    /// `(previous, set)` power profiles.
    pub power: Option<(String, String)>,
}

impl Owned {
    pub fn format(&self) -> String {
        let mut out = format!(
            "version=1\ndnd={}\nidle={}\n",
            u8::from(self.dnd),
            u8::from(self.idle)
        );
        if let Some((a, b)) = &self.power {
            out.push_str(&format!("power_prev={a}\npower_set={b}\n"));
        }
        out
    }

    pub fn parse(text: &str) -> Self {
        let mut o = Owned::default();
        let (mut prev, mut set) = (None, None);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("dnd", v)) => o.dnd = v == "1",
                Some(("idle", v)) => o.idle = v == "1",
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
}

/// The world `niructl mode apply` sees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// `None`: no notification daemon answers.
    pub dnd: Option<bool>,
    /// Who holds `_NIRU_IDLE_INHIBIT`, if anyone.
    pub idle_holder: Option<String>,
    /// The active power profile and whether `performance` exists.
    pub power: Option<(String, bool)>,
    /// Studio mode is on (it owns DND, the power profile and the idle
    /// inhibition while it is) and takes DND (`[studio] dnd`).
    pub studio_on: bool,
    pub studio_dnd: bool,
    /// Presenting is on (it owns DND while it is).
    pub presenting: bool,
}

/// One change `niructl mode apply` makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Dnd(bool),
    IdleSet,
    IdleClear,
    /// Set this power profile.
    Power(String),
    /// Put this profile back (the power source may decide otherwise).
    PowerRestore(String),
}

/// The changes that make the effects match `want`, and what is owned
/// afterwards. Nothing is taken from another layer: what studio or
/// presenting holds is left to them and picked up when they let go.
pub fn plan(want: Wants, now: &Now, owned: &Owned) -> (Vec<Step>, Owned) {
    let mut steps = Vec::new();
    let mut next = owned.clone();
    // Do Not Disturb.
    let others_dnd = (now.studio_on && now.studio_dnd) || now.presenting;
    if want.dnd {
        if now.dnd == Some(false) {
            steps.push(Step::Dnd(true));
            next.dnd = true;
        }
    } else if owned.dnd && !others_dnd {
        if now.dnd == Some(true) {
            steps.push(Step::Dnd(false));
        }
        next.dnd = false;
    }
    // The idle inhibition (studio holds it while it is on).
    let holder = now.idle_holder.as_deref();
    if want.idle {
        if holder.is_none() && !now.studio_on {
            steps.push(Step::IdleSet);
            next.idle = true;
        }
    } else if owned.idle {
        if holder == Some(IDLE_HOLDER) {
            steps.push(Step::IdleClear);
        }
        next.idle = false;
    }
    // The power profile: studio decides while it is on.
    if !now.studio_on {
        if let Some((active, has_performance)) = &now.power {
            if want.performance {
                if active != "performance" && *has_performance {
                    let prev = owned
                        .power
                        .as_ref()
                        .map(|(p, _)| p.clone())
                        .unwrap_or_else(|| active.clone());
                    steps.push(Step::Power("performance".into()));
                    next.power = Some((prev, "performance".into()));
                }
            } else if let Some((prev, set)) = &owned.power {
                if active == set {
                    steps.push(Step::PowerRestore(prev.clone()));
                }
                next.power = None;
            }
        }
    }
    (steps, next)
}

/// Everything back as it was: the session ends.
pub fn release_all(now: &Now, owned: &Owned) -> (Vec<Step>, Owned) {
    let mut free = now.clone();
    free.studio_on = false;
    free.presenting = false;
    plan(Wants::default(), &free, owned)
}

#[cfg(test)]
mod tests {
    /// Mode icons must be Font Awesome 4 glyphs (U+F000..U+F2E0): every
    /// Nerd Font has them and so does a host with only Font Awesome 4.
    #[test]
    fn mode_icons_are_font_awesome_4_glyphs() {
        for m in super::MODES {
            assert!(
                m.icon
                    .chars()
                    .all(|c| (0xf000..=0xf2e0).contains(&u32::from(c))),
                "{}: {:?}",
                m.name,
                m.icon
            );
        }
    }

    #[test]
    fn every_mode_has_its_nirufont_icon() {
        for m in super::MODES {
            assert_eq!(m.icon_name(), format!("mode-{}", m.name));
        }
    }

    use super::*;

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
        assert_eq!(resolve(&layers(None)), ("normal".into(), "manual".into()));
        assert_eq!(active_layers(&layers(None)), vec!["normal"]);
    }

    #[test]
    fn the_manual_choice_round_trips() {
        let m = Manual {
            name: "game".into(),
            until: Some(1_800_000_000),
            since: 1_799_999_000,
        };
        assert_eq!(Manual::parse(&m.format()), Some(m));
        assert_eq!(Manual::parse("version=1\nname=normal\n"), None);
        assert_eq!(Manual::parse("version=1\nname=party\n"), None);
        assert_eq!(Manual::parse(""), None);
    }

    fn now() -> Now {
        Now {
            dnd: Some(false),
            idle_holder: None,
            power: Some(("balanced".into(), true)),
            ..Now::default()
        }
    }

    #[test]
    fn focus_turns_dnd_on_and_back_off() {
        let (steps, owned) = plan(wants(Some("focus"), false), &now(), &Owned::default());
        assert_eq!(steps, vec![Step::Dnd(true)]);
        assert!(owned.dnd);
        let mut on = now();
        on.dnd = Some(true);
        let (steps, owned) = plan(wants(None, false), &on, &owned);
        assert_eq!(steps, vec![Step::Dnd(false)]);
        assert_eq!(owned, Owned::default());
    }

    #[test]
    fn dnd_already_on_is_not_taken_and_not_turned_off() {
        let mut on = now();
        on.dnd = Some(true);
        let (steps, owned) = plan(wants(Some("focus"), false), &on, &Owned::default());
        assert!(steps.is_empty());
        assert!(!owned.dnd);
        let (steps, _) = plan(wants(None, false), &on, &owned);
        assert!(steps.is_empty(), "never turned off what it did not turn on");
    }

    #[test]
    fn studio_keeps_dnd_while_focus_ends_and_it_goes_when_studio_does() {
        // Focus took DND; studio came on (REAPER) and found it on.
        let owned = Owned {
            dnd: true,
            ..Owned::default()
        };
        let mut s = now();
        s.dnd = Some(true);
        s.studio_on = true;
        s.studio_dnd = true;
        let (steps, kept) = plan(wants(None, false), &s, &owned);
        assert!(steps.is_empty(), "studio still wants DND: {steps:?}");
        assert!(kept.dnd, "owned until studio lets go");
        s.studio_on = false;
        let (steps, gone) = plan(wants(None, false), &s, &kept);
        assert_eq!(steps, vec![Step::Dnd(false)]);
        assert!(!gone.dnd);
    }

    #[test]
    fn studio_ending_under_focus_gets_dnd_back() {
        // Studio owned DND and turned it off when REAPER closed.
        let (steps, owned) = plan(wants(Some("focus"), false), &now(), &Owned::default());
        assert_eq!(steps, vec![Step::Dnd(true)]);
        assert!(owned.dnd);
    }

    #[test]
    fn game_sets_performance_and_restores_unless_changed_or_studio_runs() {
        let (steps, owned) = plan(wants(Some("game"), false), &now(), &Owned::default());
        assert!(steps.contains(&Step::Power("performance".into())));
        assert!(steps.contains(&Step::Dnd(true)));
        assert!(steps.contains(&Step::IdleSet));
        assert_eq!(owned.power, Some(("balanced".into(), "performance".into())));
        let mut perf = now();
        perf.power = Some(("performance".into(), true));
        perf.dnd = Some(true);
        perf.idle_holder = Some(IDLE_HOLDER.into());
        // Studio running: the profile is its business, ownership is kept.
        // (Studio holds the idle inhibition itself while it is on.)
        let mut studio = perf.clone();
        studio.studio_on = true;
        studio.idle_holder = Some("studio".into());
        let (steps, kept) = plan(wants(None, false), &studio, &owned);
        assert!(!steps.iter().any(|s| matches!(s, Step::PowerRestore(_))));
        assert!(kept.power.is_some());
        assert!(!kept.idle, "studio replaced the mode's idle holder");
        // Studio gone: restored.
        let (steps, done) = plan(wants(None, false), &perf, &kept);
        assert!(steps.contains(&Step::PowerRestore("balanced".into())));
        assert_eq!(done, Owned::default());
        // Without studio in between the mode's idle holder goes too.
        let (steps, _) = plan(wants(None, false), &perf, &owned);
        assert!(steps.contains(&Step::IdleClear));
        // Changed by hand meanwhile: left alone.
        let mut hand = perf.clone();
        hand.power = Some(("power-saver".into(), true));
        let (steps, _) = plan(wants(None, false), &hand, &owned);
        assert!(!steps.iter().any(|s| matches!(s, Step::PowerRestore(_))));
    }

    #[test]
    fn the_idle_inhibition_of_studio_is_never_taken_over() {
        let mut s = now();
        s.idle_holder = Some("studio".into());
        s.studio_on = true;
        let (steps, owned) = plan(wants(Some("meeting"), false), &s, &Owned::default());
        assert!(!steps.contains(&Step::IdleSet));
        assert!(!owned.idle);
        // Presenting by NIRUPRES keeps the screen awake.
        assert!(wants(None, true).idle);
        assert!(!wants(Some("focus"), false).idle);
    }

    #[test]
    fn release_all_puts_everything_back() {
        let owned = Owned {
            dnd: true,
            idle: true,
            power: Some(("balanced".into(), "performance".into())),
        };
        let n = Now {
            dnd: Some(true),
            idle_holder: Some(IDLE_HOLDER.into()),
            power: Some(("performance".into(), true)),
            studio_on: true,
            studio_dnd: true,
            presenting: true,
        };
        let (steps, after) = release_all(&n, &owned);
        assert_eq!(steps.len(), 3, "{steps:?}");
        assert_eq!(after, Owned::default());
        assert_eq!(Owned::parse(&owned.format()), owned);
    }

    #[test]
    fn every_mode_has_its_info() {
        assert_eq!(names(), crate::bindings::DESKTOP_MODES.to_vec());
        for m in MODES {
            assert_eq!(m.icon.chars().count(), 1);
            assert!(!m.description.is_empty());
        }
    }
}
