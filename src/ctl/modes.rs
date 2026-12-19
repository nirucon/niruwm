//! niructl commands of NIRUWM 0.43: desktop modes (`mode list|set|default|
//! status|baseline`, the internal `mode apply`; baselines since 0.47), `layouts --json`, the `layout set|next|prev|
//! ratio|master|scroll` forms and `window focus|close ID`.
//!
//! Every change goes through `niructl do`, so a key, the launcher, a script
//! and the bar all run the same action in the window manager.

use super::*;
use crate::desktop_mode as dm;

fn run_do(action: String) -> Result<()> {
    match do_command(&[action]) {
        0 => Ok(()),
        code => std::process::exit(code),
    }
}

/// A root property as text, however long.
fn root_text_long(
    c: &x11rb::rust_connection::RustConnection,
    root: Window,
    name: &str,
) -> Option<String> {
    let atom = atom_named(c, name).ok()?;
    let reply = c
        .get_property(false, root, atom, AtomEnum::ANY, 0, 1 << 20)
        .ok()?
        .reply()
        .ok()?;
    (reply.type_ != x11rb::NONE).then(|| String::from_utf8_lossy(&reply.value).into_owned())
}

/// The `mode` object the window manager publishes in `_NIRUWM_STATE`.
pub(crate) fn published_mode() -> Option<serde_json::Value> {
    let (c, s) = x11rb::connect(None).ok()?;
    let root = c.setup().roots[s].root;
    let text = root_text_long(&c, root, "_NIRUWM_STATE")?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("mode").cloned().filter(|m| m.is_object())
}

fn minutes_arg(args: &[String]) -> Result<Option<u32>> {
    let mut minutes = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--minutes" {
            let v = args.get(i + 1).ok_or("--minutes needs a number")?;
            let m: u32 = v
                .parse()
                .map_err(|_| format!("--minutes needs a number, not {v:?}"))?;
            if !(1..=1440).contains(&m) {
                return Err("--minutes is 1 to 1440".into());
            }
            minutes = Some(m);
            i += 1;
        } else if let Some(v) = args[i].strip_prefix("--minutes=") {
            minutes = Some(
                v.parse()
                    .map_err(|_| format!("--minutes needs a number, not {v:?}"))?,
            );
        }
        i += 1;
    }
    Ok(minutes)
}

/// Every mode as the config defines them.
fn catalog() -> Vec<dm::Mode> {
    dm::catalog(&Config::load().unwrap_or_default().modes)
}

fn set_mode(name: &str, minutes: Option<u32>) -> Result<()> {
    let modes = catalog();
    let Some(mode) = dm::find(&modes, name) else {
        return Err(format!(
            "unknown mode {name:?}; the modes are {}",
            dm::names(&modes).join(", ")
        )
        .into());
    };
    let mut action = format!("desktop_mode {}", mode.name);
    if let Some(m) = minutes {
        action.push_str(&format!(" {m}"));
    }
    run_do(action)?;
    if mode.name == "strict" && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        println!("Strict focus is on. End it with Super+Ctrl+Escape or `niructl mode default`.");
    }
    Ok(())
}

const MODE_USAGE: &str =
    "Usage: niructl mode list [--json] | set NAME [--minutes N] | default | status [--json]\n\
       niructl mode baseline show [--json] | save | reset\n\
Modes: default meeting focus strict studio evening present game, and [[modes.custom]].\n\
`normal` and `clear` mean default. Older forms still work: mode focus [MIN],\n\
mode presentation [MIN], mode clear, mode stop.";

fn mode_json(m: &dm::Mode, active: &str) -> serde_json::Value {
    let glyph = m.nirufont_char();
    serde_json::json!({
        "name": m.name,
        "label": m.label,
        "icon": m.icon,
        "nirufont_icon": glyph.to_string(),
        "icon_name": m.nirufont,
        "nirufont": m.nirufont,
        "description": m.description,
        "active": m.name == active,
        "takes_minutes": m.takes_minutes,
        "minutes": m.def.minutes.unwrap_or(0),
        "bar": m.bar(),
        "custom": m.custom,
    })
}

/// The mode the window manager reports, with the contract's fields even
/// from an older manager.
fn mode_status_value(modes: &[dm::Mode]) -> serde_json::Value {
    let mut mode = published_mode().unwrap_or_else(
        || serde_json::json!({"active": dm::DEFAULT, "source": "manual", "until": null}),
    );
    let active = mode["active"]
        .as_str()
        .map(|a| dm::canonical(a).to_string())
        .unwrap_or_else(|| dm::DEFAULT.into());
    let found = dm::find(modes, &active);
    mode["active"] = serde_json::json!(active);
    if mode.get("bar").and_then(|b| b.as_str()).is_none() {
        mode["bar"] = serde_json::json!(found.map(|m| m.bar()).unwrap_or("full"));
    }
    if mode.get("label").and_then(|b| b.as_str()).is_none() {
        mode["label"] = serde_json::json!(found.map(|m| m.label.clone()).unwrap_or(active));
    }
    if let Some(obj) = mode.as_object_mut() {
        obj.remove("event");
    }
    mode
}

/// `niructl mode baseline show|save|reset`.
fn baseline_command(words: &[&str], json: bool) -> Result<()> {
    match words.first().copied().unwrap_or("show") {
        "show" => {
            let saved = dm::Baseline::load();
            if json {
                let v = match &saved {
                    Some(b) => serde_json::json!({
                        "saved": true,
                        "path": dm::Baseline::path(),
                        "brightness": b.brightness,
                        "night_light": b.night_light.as_ref().map(|n| serde_json::json!({
                            "on": n.on, "kelvin": n.kelvin, "schedule": n.schedule,
                        })),
                        "volume": b.volume,
                        "mic_level": b.mic_level,
                        "mic_muted": b.mic_muted,
                        "power_profile": b.power_profile,
                        "dnd": b.dnd,
                    }),
                    None => serde_json::json!({"saved": false, "path": dm::Baseline::path()}),
                };
                println!("{v}");
            } else {
                match saved {
                    Some(b) => print!("{}", b.to_text()),
                    None => println!(
                        "No baseline yet: it is taken from the current settings the first time a mode is chosen (or with `niructl mode baseline save`)."
                    ),
                }
            }
            Ok(())
        }
        "save" => {
            let b = dm::capture(&mut RealBackend::new());
            b.save()?;
            println!(
                "Saved this computer's default to {}",
                dm::Baseline::path().display()
            );
            Ok(())
        }
        "reset" => {
            match std::fs::remove_file(dm::Baseline::path()) {
                Ok(()) => println!("Forgot the baseline; the next mode change takes a new one."),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    println!("There was no baseline.")
                }
                Err(e) => return Err(e.into()),
            }
            Ok(())
        }
        other => Err(format!("mode baseline: unknown {other:?}\n{MODE_USAGE}").into()),
    }
}

/// `niructl mode ...`.
pub(crate) fn mode_command(args: &[String]) -> Result<()> {
    let quiet = args.iter().any(|a| a == "--quiet");
    let json = args.iter().any(|a| a == "--json");
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with("--"))
        .filter(|a| a.parse::<u32>().is_err() || a.is_empty())
        .collect();
    let numbers: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| a.parse::<u32>().is_ok())
        .collect();
    let modes = catalog();
    match words.first().copied().unwrap_or("status") {
        "list" => {
            let active = mode_status_value(&modes)["active"]
                .as_str()
                .unwrap_or(dm::DEFAULT)
                .to_string();
            if json {
                let list: Vec<serde_json::Value> =
                    modes.iter().map(|m| mode_json(m, &active)).collect();
                println!("{}", serde_json::Value::Array(list));
            } else {
                for m in &modes {
                    let mark = if m.name == active { "*" } else { " " };
                    println!("{mark} {:<9} {}", m.name, m.description);
                }
            }
            Ok(())
        }
        "status" => {
            let mode = mode_status_value(&modes);
            if json {
                println!("{mode}");
            } else {
                let active = mode["active"].as_str().unwrap_or(dm::DEFAULT);
                let source = mode["source"].as_str().unwrap_or("manual");
                match mode["until"].as_u64() {
                    Some(u) => println!(
                        "{active} ({source}), {} min left",
                        u.saturating_sub(now_secs()).div_ceil(60)
                    ),
                    None if active == dm::DEFAULT => println!("{}", dm::DEFAULT),
                    None => println!("{active} ({source})"),
                }
            }
            Ok(())
        }
        "baseline" => baseline_command(words.get(1..).unwrap_or_default(), json),
        "set" => {
            let name = words.get(1).ok_or(MODE_USAGE)?;
            set_mode(name, minutes_arg(args)?)
        }
        "clear" | "default" | "normal" => {
            if args.iter().any(|a| a == "--session-end") {
                // Logging out: put back what the mode changed, but keep the
                // choice for the next login (the manager may be gone).
                mode_stop(true)?;
                return mode_apply(true, false, quiet);
            }
            set_mode(dm::DEFAULT, None)
        }
        "apply" => mode_apply(
            args.iter().any(|a| a == "--release"),
            args.iter().any(|a| a == "--after-call"),
            quiet,
        ),
        // The forms of NIRUWM 0.42.
        old @ ("focus" | "presentation") => {
            let minutes = match (minutes_arg(args)?, numbers.first()) {
                (Some(m), _) => m,
                (None, Some(v)) => v
                    .parse::<u32>()
                    .map_err(|_| "mode minutes must be a number")?,
                (None, None) if old == "focus" => 25,
                (None, None) => 60,
            }
            .clamp(1, 480);
            mode_stop(true)?;
            set_mode(
                if old == "focus" { "focus" } else { "present" },
                Some(minutes),
            )
        }
        "stop" => {
            mode_stop(true)?;
            if do_send(&format!("desktop_mode {}", dm::DEFAULT)).is_err() && !quiet {
                println!("no window manager runs; nothing else to stop");
            }
            Ok(())
        }
        // A timer process of NIRUWM 0.42 still running after an update.
        "expire" => mode(args),
        "-h" | "help" => {
            println!("{MODE_USAGE}");
            Ok(())
        }
        name if dm::find(&modes, name).is_some() => set_mode(name, minutes_arg(args)?),
        other => Err(format!("mode: unknown {other:?}\n{MODE_USAGE}").into()),
    }
}

/// The real computer for the mode effects: niructl's own helpers.
pub(crate) struct RealBackend {
    cfg: Config,
}

impl RealBackend {
    pub(crate) fn new() -> Self {
        Self {
            cfg: Config::load().unwrap_or_default(),
        }
    }

    fn wpctl_get(&self, node: &str) -> Option<(u32, bool)> {
        let wpctl = program("wpctl")?;
        let text = provider_query(&wpctl, &["get-volume".into(), node.into()]).ok()?;
        let value = text
            .trim()
            .strip_prefix("Volume:")?
            .split_whitespace()
            .next()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)?;
        Some(((value * 100.0).round() as u32, text.contains("[MUTED]")))
    }

    fn wpctl_set(&self, args: &[String]) -> std::result::Result<(), String> {
        let wpctl = program("wpctl").ok_or("wpctl is not installed")?;
        provider_query(&wpctl, args)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

impl dm::Backend for RealBackend {
    fn displays(&mut self) -> Vec<dm::Display> {
        ctl_brightness::displays(true)
    }
    fn set_brightness(&mut self, display: &str, percent: u32) -> std::result::Result<(), String> {
        ctl_brightness::set_display(display, percent).map_err(|e| e.to_string())
    }
    fn night_light(&mut self) -> Option<dm::NightLightState> {
        if !which("gammastep") {
            return None;
        }
        let light = NightLight::new(&self.cfg);
        let shown = light.shown();
        Some(dm::NightLightState {
            on: shown.is_some() && light.tinted(),
            kelvin: shown,
            schedule: light.nl.mode != "manual",
        })
    }
    fn set_night_light(&mut self, t: &dm::NightTarget) -> std::result::Result<(), String> {
        if !which("gammastep") {
            return Ok(());
        }
        let light = NightLight::new(&self.cfg);
        let r = match t {
            dm::NightTarget::Off => light.off(false).and_then(|()| light.remember("off")),
            dm::NightTarget::On(k) => {
                let kelvin = k.unwrap_or_else(|| light.on_temperature());
                light
                    .apply(kelvin, false)
                    .and_then(|()| light.remember_at("on", *k))
            }
            dm::NightTarget::Schedule => light.follow_schedule(),
        };
        r.map_err(|e| e.to_string())
    }
    fn volume(&mut self) -> Option<(u32, bool)> {
        self.wpctl_get(SINK)
    }
    fn set_volume(&mut self, percent: u32) -> std::result::Result<(), String> {
        self.wpctl_set(&[
            "set-volume".into(),
            SINK.into(),
            format!("{:.2}", f64::from(percent) / 100.0),
        ])
    }
    fn mic(&mut self) -> Option<(u32, bool)> {
        self.wpctl_get(SOURCE)
    }
    fn set_mic_level(&mut self, percent: u32) -> std::result::Result<(), String> {
        self.wpctl_set(&[
            "set-volume".into(),
            SOURCE.into(),
            format!("{:.2}", f64::from(percent) / 100.0),
        ])
    }
    fn set_mic_muted(&mut self, muted: bool) -> std::result::Result<(), String> {
        self.wpctl_set(&[
            "set-mute".into(),
            SOURCE.into(),
            if muted { "1" } else { "0" }.into(),
        ])
    }
    fn power(&mut self) -> Option<(String, Vec<String>)> {
        program("powerprofilesctl")?;
        power_profile_state().ok().map(|p| (p.active, p.profiles))
    }
    fn power_for_baseline(&mut self) -> Option<String> {
        let (active, _) = self.power()?;
        let cfg = &self.cfg.battery;
        let source = power_source();
        let auto = power_auto_read();
        let low = power_auto_low(cfg, &source, auto.low);
        let decides = cfg.profile_for(&source, low).is_some();
        Some(dm::capture_power(active, decides, auto.hold))
    }
    fn set_power(&mut self, profile: &str, by_mode: bool) -> std::result::Result<(), String> {
        // The baseline's profile gives way to the battery settings, and a
        // profile chosen by hand holds (0.53, `dm::baseline_power`).
        let profile = if by_mode {
            profile.to_string()
        } else {
            let cfg = Config::load().map(|c| c.battery).unwrap_or_default();
            let source = power_source();
            let auto = power_auto_read();
            let low = power_auto_low(&cfg, &source, auto.low);
            match dm::baseline_power(
                profile,
                cfg.profile_for(&source, low),
                auto.hold,
                &source,
                &cfg.profile_on_battery,
            ) {
                Some(p) => p,
                None => return Ok(()),
            }
        };
        if power_profile_state().is_ok_and(|p| p.active == profile) {
            return Ok(());
        }
        studio::Effects::set_power(&mut StudioEffects, &profile).map_err(|e| e.to_string())
    }
    fn dnd(&mut self) -> Option<String> {
        dnd_word()
    }
    fn set_dnd(&mut self, level: &str) -> std::result::Result<(), String> {
        dnd_set(level).map_err(|e| e.to_string())
    }
}

/// `niructl mode apply`: make this computer look like its baseline with the
/// manual choice on top, leaving to studio and presenting what they hold.
/// NIRUWM runs it after every change; `--release` (the session ends) puts
/// back the baseline's Do Not Disturb and power profile and lets go of the
/// screen. `--after-call` (the manager, when a call that turned meeting
/// mode on has ended): only what meeting changed is put back, and Do Not
/// Disturb as it was before the call unless it was changed during it.
fn mode_apply(release: bool, after_call: bool, quiet: bool) -> Result<()> {
    let (c, s) = x11rb::connect(None)?;
    let root = c.setup().roots[s].root;
    let display = std::env::var("DISPLAY").unwrap_or_default();
    // Studio and presenting change the same things: one at a time.
    let _studio = studio::lock(&display);
    let _present = present::lock(&display);
    let session = studio::Session {
        c: &c,
        root,
        display: display.clone(),
    };
    let modes = catalog();
    let manual = root_text_long(&c, root, dm::STATE)
        .as_deref()
        .and_then(dm::Manual::parse)
        .filter(|m| !m.expired(now_secs()));
    let mode = manual
        .as_ref()
        .and_then(|m| dm::find(&modes, &m.name))
        .or_else(|| dm::find(&modes, dm::DEFAULT))
        .ok_or("no default mode")?
        .clone();
    let record = root_text_long(&c, root, dm::SAVED)
        .map(|t| dm::Record::parse(&t))
        .unwrap_or_default();
    let studio_on = session.switch()?.unwrap_or(false);
    let presenting_atom = atom_named(&c, present::PROPERTY)?;
    let presenting = property_u32(&c, root, presenting_atom) == Some(1);
    let held = if release {
        Vec::new()
    } else {
        dm::held_by_layers(studio_on, presenting)
    };
    let mut backend = RealBackend::new();

    // The baseline: taken from the computer the first time a mode is chosen.
    let baseline = match dm::Baseline::load() {
        Some(b) => Some(b),
        None if !release
            && mode.name != dm::DEFAULT
            && !manual.as_ref().is_some_and(|m| m.by_hand) =>
        {
            let mut b = dm::capture(&mut backend);
            if let Some(owned) = &record.legacy {
                owned.correct(&mut b);
            }
            // Studio or presenting already on: what they found, not what
            // they set, is this computer's own.
            if studio_on {
                if let Some(saved) = session
                    .get(studio::SAVED)
                    .ok()
                    .flatten()
                    .and_then(|t| studio::Saved::parse(&t))
                {
                    if saved.dnd && b.dnd.is_some() {
                        b.dnd = Some("off".into());
                    }
                    // `auto` (0.53): the battery settings decide anyway.
                    if let (Some((prev, _)), Some(p)) = (&saved.power, &b.power_profile) {
                        if p != dm::AUTO_POWER {
                            b.power_profile = Some(prev.clone());
                        }
                    }
                }
            }
            if presenting {
                if let Some(Some(false)) = present::read(&display).map(|p| p.dnd_before) {
                    if b.dnd.is_some() {
                        b.dnd = Some("off".into());
                    }
                }
            }
            if let Err(e) = b.save() {
                eprintln!("niructl mode apply: cannot save the baseline: {e}");
            }
            if !quiet {
                println!("mode: captured this computer's baseline");
            }
            Some(b)
        }
        None => None,
    };
    let target = match &baseline {
        Some(b) => dm::target(b, &mode.def),
        None => dm::Target::default(),
    };
    let by_hand = manual.as_ref().is_some_and(|m| m.by_hand);
    let (todo, next) = if by_hand || (record.by_hand && mode.name == dm::DEFAULT && !release) {
        // `niructl studio on|off` and `present on|off` by hand: their own
        // command changes and puts back; the baseline is not involved.
        (
            dm::Target::default(),
            dm::Record {
                applied: Some(mode.name.clone()),
                by_hand,
                ..dm::Record::default()
            },
        )
    } else if release {
        let mut t = dm::Target::default();
        if let Some(b) = &baseline {
            let base = dm::target(b, &crate::config::ModeDef::default());
            t.dnd = base.dnd;
            t.power = base.power;
        }
        (
            t,
            dm::Record {
                applied: None,
                ..dm::Record::default()
            },
        )
    } else {
        dm::plan(&record, &mode.name, &target, &held)
    };
    // A meeting a call turned on, and its end: only the keys meeting
    // defines change (never the microphone), and Do Not Disturb comes back
    // as it was before the call.
    let auto_call = !release && manual.as_ref().is_some_and(|m| m.auto) && mode.name == "meeting";
    let (todo, next) = if auto_call || (after_call && !release) {
        let meeting = dm::find(&modes, "meeting")
            .map(|m| m.def.clone())
            .unwrap_or_default();
        let mut todo = dm::call_keys(&todo, &meeting);
        let mut next = next;
        let dnd_free = !held.contains(&dm::Held::Dnd);
        if auto_call {
            next.dnd_before = record.dnd_before.clone().or_else(|| {
                (record.applied.as_deref() != Some("meeting"))
                    .then(|| dm::Backend::dnd(&mut backend))
                    .flatten()
            });
        } else if dnd_free {
            let now = dm::Backend::dnd(&mut backend);
            let meeting_dnd = baseline
                .as_ref()
                .map(|b| dm::target(b, &meeting).dnd)
                .unwrap_or_else(|| meeting.dnd.clone());
            todo.dnd = dm::dnd_after_call(now, meeting_dnd, record.dnd_before.clone()).or(todo.dnd);
        }
        (todo, next)
    } else {
        (todo, next)
    };
    for e in dm::apply(&mut backend, &todo) {
        eprintln!("niructl mode apply: {e}");
    }
    if !quiet && todo != dm::Target::default() {
        println!("mode: applied {} ({todo:?})", mode.name);
    }

    // The screen kept awake: the mode's own holder only, never studio's.
    let want_idle = !release && dm::wants_idle(Some(&mode.def), presenting);
    let holder = session
        .get(studio::IDLE_INHIBIT)?
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    if want_idle && holder.is_none() && !studio_on {
        session.set(studio::IDLE_INHIBIT, dm::IDLE_HOLDER)?;
    } else if !want_idle && holder.as_deref() == Some(dm::IDLE_HOLDER) {
        session.delete(studio::IDLE_INHIBIT)?;
    }

    let atom = atom_named(&c, dm::SAVED)?;
    if release {
        c.delete_property(root, atom)?;
    } else {
        let utf8 = atom_named(&c, "UTF8_STRING")?;
        c.change_property8(
            PropMode::REPLACE,
            root,
            atom,
            utf8,
            next.format().as_bytes(),
        )?;
    }
    c.get_input_focus()?.reply()?;
    Ok(())
}

/// `niructl layouts [--json]`.
pub(crate) fn layouts_command(args: &[String]) -> Result<()> {
    let all = layout::Layout::all();
    if args.iter().any(|a| a == "--json") {
        let list: Vec<serde_json::Value> = all
            .iter()
            .map(|l| {
                let info = l.info();
                serde_json::json!({
                    "name": l.name(),
                    "label": info.label,
                    "key": info.key,
                    "icon": info.icon,
                    "nirufont_icon": info.nirufont.to_string(),
                    "icon_name": nirufont_icons::name_of(info.nirufont).unwrap_or("layout"),
                    "description": l.describe(),
                })
            })
            .collect();
        println!("{}", serde_json::Value::Array(list));
        return Ok(());
    }
    println!("NIRUWM layouts, in cycling order:");
    for l in all {
        let info = l.info();
        let key = if info.key.is_empty() { "-" } else { info.key };
        println!("  {:<18} {:<20} {}", l.name(), key, l.describe());
    }
    println!();
    println!("Change with the key above, or: niructl layout set NAME");
    println!("Cycle with Super+Ctrl+period and Super+Ctrl+comma (niructl layout next|prev).");
    println!("Scroll column width: Super+Ctrl+W, or niructl layout scroll width 1/3|1/2|2/3|full|next|prev.");
    Ok(())
}

/// The 0.43 forms of `niructl layout`; `None` for the older ones.
pub(crate) fn layout_subcommand(rest: &[String]) -> Option<Result<()>> {
    let w: Vec<&str> = rest.iter().map(String::as_str).collect();
    Some(match w.as_slice() {
        ["set", name] => match bindings::LayoutId::from_name(name) {
            Some(_) => run_do(format!("layout {name}")),
            None => Err(format!("unknown layout {name}; see niructl layouts").into()),
        },
        ["next"] => run_do("layout_next".into()),
        ["prev"] | ["previous"] => run_do("layout_prev".into()),
        ["ratio", "set", v] | ["ratio", v] => run_do(format!("master_ratio {v}")),
        ["master", "set", v] | ["master", v] => run_do(format!("nmaster {v}")),
        ["scroll", "width", v] => run_do(format!("scroll_width {v}")),
        ["cfact", v] => run_do(format!("cfact {v}")),
        ["set"] | ["ratio", ..] | ["master", ..] | ["scroll", "width", ..] | ["cfact", ..] => Err(
            "usage: niructl layout set NAME | next | prev | ratio set R | master set N | scroll width W | cfact F"
                .into(),
        ),
        _ => return None,
    })
}

/// `niructl window focus|close ID`.
pub(crate) fn window_command(args: &[String]) -> Result<()> {
    let w: Vec<&str> = args.iter().map(String::as_str).collect();
    match w.as_slice() {
        [op @ ("focus" | "close"), id] => {
            if bindings::window_id(id).is_none() {
                return Err(format!("window id {id:?}: use 0x2a00007 or a decimal number").into());
            }
            run_do(format!("{op}_window {id}"))
        }
        _ => Err("usage: niructl window focus|close ID".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_names_and_the_older_forms_are_left_to_the_old_code() {
        for words in [
            &["scroll"][..],
            &["monocle"],
            &["columns", "2"],
            &["show"],
            &["save"],
            &[],
        ] {
            let rest: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            assert!(layout_subcommand(&rest).is_none(), "{words:?}");
        }
        let bad: Vec<String> = ["scroll", "width"].iter().map(|w| w.to_string()).collect();
        assert!(matches!(layout_subcommand(&bad), Some(Err(_))));
    }
}
