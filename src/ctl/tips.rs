//! `niructl tip` (NIRUWM 0.51): NIRUX tips through NIRUNOTIFY.
//!
//! - `niructl tip` / `tip next`: show the next tip now;
//! - `tip --list`: every tip, with the user's own keys, and whether it was
//!   shown, is new, or is skipped (the feature is in use, or its key is gone);
//! - `tip on|off`: `enabled` in `~/.config/nirux/tips.toml`;
//! - `tip status`: the settings and the state;
//! - `tip --auto`: what NIRUWM starts a while after a fresh login and after
//!   each unlock. It shows a tip only when one is due (daily, weekly, or after
//!   updates only), the screen is unlocked, Do Not Disturb is off and the
//!   desktop is in the default or evening mode (not meeting, also the
//!   automatic one, focus, strict, studio, presenting or game); otherwise it
//!   exits and the next login or unlock tries again. Nothing stays running.
//!
//! The notification is low urgency from "NIRUX", category `x-nirux.tip`, and
//! stays in the notification centre. Its actions are run by NIRUNOTIFY
//! itself (`x-nirux-open` hints), so they work after this command has
//! exited: "Show more" (the manual section), "Next tip", "Turn off tips".

use super::*;
use crate::tips::{self, Frequency, Tip};
use std::collections::{BTreeMap, BTreeSet};

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
}

fn settings_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("nirux/tips.toml")
}

fn state_path() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("nirux/tips")
}

/// The installed manual (NIRUX's current program generation), or
/// `$NIRUX_MANUAL`.
fn manual_dir() -> PathBuf {
    std::env::var_os("NIRUX_MANUAL")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share").join("nirux/current/manual"))
}

/// The installed NIRUX version (`suite X` in the generation's manifest).
fn installed_version() -> String {
    let manifest = manual_dir().join("../manifest");
    fs::read_to_string(manifest)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("suite ").map(|v| v.trim().to_string()))
        })
        .unwrap_or_default()
}

fn load_settings() -> Result<tips::Settings> {
    match fs::read_to_string(settings_path()) {
        Ok(text) => Ok(tips::parse_settings(&text)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(tips::Settings::default()),
        Err(e) => Err(format!("{}: {e}", settings_path().display()).into()),
    }
}

/// On unless set off; not set, off on a server or blade chassis.
fn enabled(settings: &tips::Settings) -> (bool, &'static str) {
    match settings.enabled {
        Some(true) => (true, "on"),
        Some(false) => (false, "off"),
        None => {
            let chassis = fs::read_to_string("/sys/class/dmi/id/chassis_type").unwrap_or_default();
            if tips::server_chassis(&chassis) {
                (false, "off on a server (turn on with niructl tip on)")
            } else {
                (true, "on (default)")
            }
        }
    }
}

fn load_state() -> tips::State {
    tips::State::parse(&fs::read_to_string(state_path()).unwrap_or_default())
}

fn save_state(state: &tips::State) -> Result<()> {
    let path = state_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, state.format())?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

fn today() -> i64 {
    use chrono::Datelike;
    i64::from(Local::now().date_naive().num_days_from_ce())
}

/// The live key table: the user's keys, with the cheat sheet's words.
fn live_keys() -> (Vec<tips::Key>, BTreeSet<String>) {
    let defaults = bindings::Action::defaults();
    let effective = Config::load()
        .map(|c| c.effective_keys())
        .unwrap_or_else(|_| defaults.clone());
    let sheet = keysheet::build(&effective, &defaults, None);
    let keys = sheet
        .entries
        .into_iter()
        .filter_map(|e| {
            Some(tips::Key {
                action: e.action?,
                label: e.label,
                description: e.description,
                group: e.group,
            })
        })
        .filter(|k| k.action != "unbind")
        .collect();
    let default_actions = defaults.into_iter().map(|b| b.action).collect();
    (keys, default_actions)
}

/// action -> the user's keys for it.
type KeyMap = BTreeMap<String, Vec<String>>;

/// Every tip: the catalogue, then a tip per uncovered default key.
fn all_tips() -> Result<(Vec<Tip>, KeyMap)> {
    let path = manual_dir().join("tips.toml");
    let text = fs::read_to_string(&path).map_err(|e| {
        format!(
            "no tips catalogue at {} ({e}); it comes with the NIRUX manual",
            path.display()
        )
    })?;
    let mut list = tips::parse_catalogue(&text)?;
    let (keys, defaults) = live_keys();
    list.extend(tips::key_tips(&keys, &defaults, &list));
    Ok((list, tips::key_map(&keys)))
}

fn config_doc(name: &str) -> Option<toml::Value> {
    let rel = tips::config_file(name)?;
    let text = fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config").join(rel)).ok()?;
    toml::from_str(&text).ok()
}

fn in_use(tip: &Tip) -> bool {
    let state_home = xdg("XDG_STATE_HOME", ".local/state");
    let config = |name: &str| config_doc(name);
    let state = |p: &str| state_home.join(p).exists();
    tip.used
        .iter()
        .filter_map(|s| tips::parse_sign(s))
        .any(|s| tips::sign_holds(&s, &config, &state))
}

/// Why now is not the moment, if it is not: locked, Do Not Disturb, or a
/// mode the user is busy in.
fn busy() -> Option<String> {
    let Ok((c, screen)) = x11rb::connect(None) else {
        return Some("no display".into());
    };
    let root = c.setup().roots[screen].root;
    if ready_lock(&c, root).is_some() {
        return Some("the screen is locked".into());
    }
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
    let dnd_file = xdg("XDG_STATE_HOME", ".local/state").join("nirunotify/dnd");
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    if tips::dnd_on(
        &fs::read_to_string(dnd_file).unwrap_or_default(),
        now,
        boot.trim(),
    ) {
        return Some("Do Not Disturb is on".into());
    }
    let mode = ctl_modes::published_mode()
        .and_then(|m| m["active"].as_str().map(str::to_string))
        .unwrap_or_default();
    if !tips::mode_allows(&mode) {
        return Some(format!("the desktop is in {mode} mode"));
    }
    None
}

/// `nirux manual FILE#ANCHOR` when NIRUNOTIFY can run it (plain ASCII), else
/// the chapter.
fn manual_command(target: &str) -> String {
    let safe = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.#".contains(c))
    };
    let topic = if safe(target) {
        target
    } else {
        target.split('#').next().unwrap_or(target)
    };
    format!("nirux manual {topic}")
}

fn send(tip: &Tip, body: &str) -> Result<()> {
    let hint = |key: &str, value: &str| format!("string:{key}:{value}");
    let status = std::process::Command::new("notify-send")
        .args([
            "-a",
            "NIRUX",
            "-u",
            "low",
            "-c",
            "x-nirux.tip",
            "-t",
            "15000",
        ])
        .args(["-h", &hint("x-nirux-open", &manual_command(&tip.manual))])
        .args(["-h", &hint("x-nirux-open-label", "Show more")])
        .args(["-h", &hint("x-nirux-open-2", "niructl tip next")])
        .args(["-h", &hint("x-nirux-open-2-label", "Next tip")])
        .args(["-h", &hint("x-nirux-open-3", "niructl tip off")])
        .args(["-h", &hint("x-nirux-open-3-label", "Turn off tips")])
        .arg(format!("Tip: {}", tip.title))
        .arg(body)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run notify-send: {e}"))?;
    if !status.success() {
        return Err("notify-send failed".into());
    }
    Ok(())
}

/// Pick, send and record the next tip. False when there is none to show.
fn show_next(state: &mut tips::State, frequency: Frequency) -> Result<bool> {
    let (list, keys) = all_tips()?;
    let skip = |t: &Tip| tips::render(&t.text, &keys).is_none() || in_use(t);
    let Some((tip, round)) = tips::pick(&list, state, frequency, &skip) else {
        return Ok(false);
    };
    let body = tips::render(&tip.text, &keys).unwrap_or_default();
    send(tip, &body)?;
    if round {
        state.shown.clear();
    }
    state.shown.push(tip.id.clone());
    state.last_day = Some(today());
    save_state(state)?;
    Ok(true)
}

fn set_enabled(on: bool) -> Result<()> {
    let path = settings_path();
    let text = fs::read_to_string(&path).unwrap_or_else(|_| {
        "# NIRUX tips (niructl tip, manual chapter 10). Written by niructl and NIRUSETTINGS.\n[tips]\n"
            .into()
    });
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !doc.contains_table("tips") {
        doc["tips"] = toml_edit::table();
    }
    doc["tips"]["enabled"] = toml_edit::value(on);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, doc.to_string())?;
    Ok(())
}

pub(crate) fn tip_command(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        None | Some("next") | Some("now") => {
            let mut state = load_state();
            state.see_version(&installed_version());
            let frequency = load_settings().map(|s| s.frequency).unwrap_or_default();
            // Asked for: every tip counts, also with "after updates only".
            let frequency = if frequency == Frequency::Updates {
                Frequency::Daily
            } else {
                frequency
            };
            if !show_next(&mut state, frequency)? {
                println!("no tip to show");
            }
            Ok(())
        }
        Some("--auto") => {
            // An older NIRUWM runs this after each unlock and at login, but
            // knows nothing of the reload after an update (NIRUWM 0.52):
            // this is where the first update to it gets its reload. A
            // reload started now is enough for this moment.
            if crate::ctl_auto_reload::manager_without_hook()
                && crate::ctl_auto_reload::trigger(
                    crate::auto_reload::Trigger::Unlock,
                    args.iter().any(|a| a == "--verbose"),
                )
            {
                return Ok(());
            }
            let settings = load_settings()?;
            if !enabled(&settings).0 {
                return Ok(());
            }
            let mut state = load_state();
            let before = state.clone();
            state.see_version(&installed_version());
            if state != before {
                save_state(&state)?;
            }
            if !state.due(settings.frequency, today()) {
                return Ok(());
            }
            if let Some(why) = busy() {
                // The next login or unlock tries again.
                if args.iter().any(|a| a == "--verbose") {
                    println!("tip deferred: {why}");
                }
                return Ok(());
            }
            show_next(&mut state, settings.frequency)?;
            Ok(())
        }
        Some("--list") | Some("list") => {
            let (list, keys) = all_tips()?;
            let mut state = load_state();
            state.see_version(&installed_version());
            for t in &list {
                let (mark, body) = match tips::render(&t.text, &keys) {
                    None => ("no key", t.text.clone()),
                    Some(body) if in_use(t) => ("in use", body),
                    Some(body) if state.shown.contains(&t.id) => ("shown", body),
                    Some(body) if state.is_new(t) => ("new", body),
                    Some(body) => ("", body),
                };
                println!("{:<28} {:<7} {}: {}", t.id, mark, t.title, body);
            }
            Ok(())
        }
        Some("on") | Some("off") => {
            let on = args[0] == "on";
            set_enabled(on)?;
            if on {
                println!("tips are on");
            } else {
                println!("tips are off");
                let _ = std::process::Command::new("notify-send")
                    .args([
                        "-a",
                        "NIRUX",
                        "-u",
                        "low",
                        "-c",
                        "x-nirux.tip",
                        "-t",
                        "6000",
                    ])
                    .args([
                        "-h",
                        "string:x-nirux-open:nirusettings --show nirux-tips:tips.enabled",
                    ])
                    .args(["-h", "string:x-nirux-open-label:Settings…"])
                    .arg("Tips are off")
                    .arg(
                        "Turn them on again in NIRUSETTINGS (System, Tips) or with niructl tip on.",
                    )
                    .stdin(Stdio::null())
                    .status();
            }
            Ok(())
        }
        Some("status") => {
            let settings = load_settings()?;
            let mut state = load_state();
            state.see_version(&installed_version());
            let (list, keys) = all_tips()?;
            let usable = list
                .iter()
                .filter(|t| tips::render(&t.text, &keys).is_some() && !in_use(t))
                .count();
            println!("tips: {}", enabled(&settings).1);
            println!("frequency: {}", settings.frequency.word());
            println!(
                "shown this round: {} of {usable} ({} in the catalogue and the keys)",
                state.shown.len(),
                list.len()
            );
            match state.last_day {
                Some(day) => {
                    let date = chrono::NaiveDate::from_num_days_from_ce_opt(day as i32)
                        .map(|d| d.to_string())
                        .unwrap_or_default();
                    println!("last tip: {date}");
                }
                None => println!("last tip: never"),
            }
            println!(
                "due: {}",
                if state.due(settings.frequency, today()) {
                    "yes, at the next login or unlock"
                } else {
                    "no"
                }
            );
            Ok(())
        }
        Some(other) => Err(format!(
            "tip needs nothing (show one now), next, --list, on, off or status, not {other:?}"
        )
        .into()),
    }
}
