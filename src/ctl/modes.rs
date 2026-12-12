//! niructl commands of NIRUWM 0.43: desktop modes (`mode list|set|clear`,
//! the internal `mode apply`), `layouts --json`, the `layout set|next|prev|
//! ratio|master|scroll` forms and `window focus|close ID`.
//!
//! Every change goes through `niructl do`, so a key, the launcher, a script
//! and the bar all run the same action in the window manager.

use super::*;
use crate::desktop_mode::{self as dm, Now, Owned, Step};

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
fn published_mode() -> Option<serde_json::Value> {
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

fn set_mode(name: &str, minutes: Option<u32>) -> Result<()> {
    if dm::info(name).is_none() {
        return Err(format!(
            "unknown mode {name:?}; the modes are {}",
            dm::names().join(", ")
        )
        .into());
    }
    let mut action = format!("desktop_mode {name}");
    if let Some(m) = minutes {
        action.push_str(&format!(" {m}"));
    }
    run_do(action)
}

const MODE_USAGE: &str =
    "Usage: niructl mode list [--json] | set NAME [--minutes N] | clear | status [--json]\n\
Modes: normal focus meeting present studio game.\n\
Older forms still work: mode focus [MIN], mode presentation [MIN], mode stop.";

/// `niructl mode ...`.
pub(crate) fn mode_command(args: &[String]) -> Result<()> {
    let quiet = args.iter().any(|a| a == "--quiet");
    let json = args.iter().any(|a| a == "--json");
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with("--"))
        .collect();
    match words.first().copied().unwrap_or("status") {
        "list" => {
            let mode = published_mode();
            let active = mode
                .as_ref()
                .and_then(|m| m["active"].as_str().map(str::to_string))
                .unwrap_or_else(|| "normal".into());
            if json {
                let list: Vec<serde_json::Value> = dm::MODES
                    .iter()
                    .map(|m| {
                        serde_json::json!({
                            "name": m.name,
                            "label": m.label,
                            "icon": m.icon,
                            "nirufont_icon": m.nirufont.to_string(),
                            "icon_name": m.icon_name(),
                            "description": m.description,
                            "active": m.name == active,
                            "takes_minutes": m.takes_minutes,
                        })
                    })
                    .collect();
                println!("{}", serde_json::Value::Array(list));
            } else {
                for m in dm::MODES {
                    let mark = if m.name == active { "*" } else { " " };
                    println!("{mark} {:<8} {}", m.name, m.description);
                }
            }
            Ok(())
        }
        "status" => {
            let mode = published_mode().unwrap_or_else(
                || serde_json::json!({"active": "normal", "source": "manual", "until": null}),
            );
            if json {
                println!("{mode}");
            } else {
                let active = mode["active"].as_str().unwrap_or("normal");
                let source = mode["source"].as_str().unwrap_or("manual");
                match mode["until"].as_u64() {
                    Some(u) => println!(
                        "{active} ({source}), {} min left",
                        u.saturating_sub(now_secs()).div_ceil(60)
                    ),
                    None if active == "normal" => println!("normal"),
                    None => println!("{active} ({source})"),
                }
            }
            Ok(())
        }
        "set" => {
            let name = words.get(1).ok_or(MODE_USAGE)?;
            set_mode(name, minutes_arg(args)?)
        }
        "clear" => {
            if args.iter().any(|a| a == "--session-end") {
                // Logging out: the manager may be gone already.
                let _ = do_send("desktop_mode normal");
                mode_stop(true)?;
                return mode_apply(true, quiet);
            }
            set_mode("normal", None)
        }
        "apply" => mode_apply(args.iter().any(|a| a == "--release"), quiet),
        // The forms of NIRUWM 0.42.
        old @ ("focus" | "presentation") => {
            let minutes = match words.get(1) {
                Some(v) => v
                    .parse::<u32>()
                    .map_err(|_| "mode minutes must be a number")?,
                None if old == "focus" => 25,
                None => 60,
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
            if do_send("desktop_mode normal").is_err() && !quiet {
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
        name if dm::info(name).is_some() => set_mode(name, minutes_arg(args)?),
        other => Err(format!("mode: unknown {other:?}\n{MODE_USAGE}").into()),
    }
}

/// `niructl mode apply`: make DND, the idle inhibition and the power
/// profile match the manual choice, taking nothing from studio mode or
/// presenting. NIRUWM runs it after every change; `--release` (the session
/// ends) puts everything back.
fn mode_apply(release: bool, quiet: bool) -> Result<()> {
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
    let manual = root_text_long(&c, root, dm::STATE)
        .as_deref()
        .and_then(dm::Manual::parse)
        .filter(|m| m.until.map_or(true, |u| u > now_secs()));
    let owned = root_text_long(&c, root, dm::SAVED)
        .map(|t| Owned::parse(&t))
        .unwrap_or_default();
    let studio_on = session.switch()?.unwrap_or(false);
    let presenting_atom = atom_named(&c, present::PROPERTY)?;
    let presenting = property_u32(&c, root, presenting_atom) == Some(1);
    let wants = dm::wants(manual.as_ref().map(|m| m.name.as_str()), presenting);
    let power = if program("powerprofilesctl").is_some() {
        power_profile_state()
            .ok()
            .map(|p| (p.active, p.profiles.iter().any(|x| x == "performance")))
    } else {
        None
    };
    // Ask for DND only when it matters: nirunotify answers in a moment, but
    // the helper runs after every change.
    let dnd_matters = wants.dnd || owned.dnd;
    let now = Now {
        dnd: if dnd_matters { dnd_is_on() } else { None },
        idle_holder: session
            .get(studio::IDLE_INHIBIT)?
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()),
        power,
        studio_on,
        studio_dnd: studio_on && Config::load().map(|c| c.studio.dnd).unwrap_or(true),
        presenting,
    };
    let (steps, next) = if release {
        dm::release_all(&now, &owned)
    } else {
        dm::plan(wants, &now, &owned)
    };
    let mut fx = StudioEffects;
    for step in &steps {
        let done: Result<()> = match step {
            Step::Dnd(on) => dnd_apply(*on),
            Step::IdleSet => session.set(studio::IDLE_INHIBIT, dm::IDLE_HOLDER),
            Step::IdleClear => session.delete(studio::IDLE_INHIBIT),
            Step::Power(p) => studio::Effects::set_power(&mut fx, p),
            Step::PowerRestore(p) => {
                let target = studio_restore_profile(p);
                studio::Effects::set_power(&mut fx, &target)
            }
        };
        match done {
            Ok(()) if !quiet => println!("mode: {step:?}"),
            Ok(()) => {}
            Err(e) => eprintln!("niructl mode apply: {step:?}: {e}"),
        }
    }
    // Write what is owned now (each step either worked or is retried next
    // time from the same record).
    let atom = atom_named(&c, dm::SAVED)?;
    if next == Owned::default() {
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
