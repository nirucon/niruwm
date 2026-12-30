//! `niructl kvm list|switch N|setup` (NIRUWM 0.57): the monitor's own KVM
//! switch over DDC/CI. The file format, ddcutil's answers and the key
//! table are in `src/kvm.rs`; this is the part that looks at the screens
//! and talks to the monitor through ddcutil (`nirux extras install ddc`).
//!
//! The connected screens come from the kernel (`/sys/class/drm/*/edid`,
//! `NIRUCTL_DRM_DIR` in tests), so no X server is needed and a key press
//! costs one directory read when the monitor is not there.

use super::*;
use crate::kvm::{self, Input, KvmConfig, Learned, Seen};

const HELP: &str = "Usage: niructl kvm [list [--json]] | switch N|HOST [--quiet] | setup [--monitor CONNECTOR] [--input N=VALUE[:HOST[:LABEL]]]... [--dry-run]";

/// The connected screens with an EDID: (DRM connector, identity).
pub(crate) fn connected() -> Vec<(String, Seen)> {
    let dir = std::env::var_os("NIRUCTL_DRM_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/drm"));
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((card, connector)) = name.split_once('-') else {
            continue;
        };
        if !card.starts_with("card") {
            continue;
        }
        let path = e.path();
        let status = fs::read_to_string(path.join("status")).unwrap_or_default();
        if status.trim() != "connected" {
            continue;
        }
        let Ok(bytes) = fs::read(path.join("edid")) else {
            continue;
        };
        if let Some(seen) = parse_edid(&bytes).as_ref().and_then(Seen::from_json) {
            out.push((connector.to_string(), seen));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The first configured monitor that is connected, with its connector.
fn present(cfg: &KvmConfig) -> Option<(usize, String, Seen)> {
    let screens = connected();
    for (i, m) in cfg.monitor.iter().enumerate() {
        if let Some((conn, seen)) = screens.iter().find(|(_, s)| m.matches(s)) {
            return Some((i, conn.clone(), seen.clone()));
        }
    }
    None
}

/// Whether the keys of `kvm.toml` apply now: a monitor of the file is
/// connected. The cheat sheet hides them otherwise.
pub(crate) fn active() -> bool {
    match kvm::load() {
        Ok(Some(c)) => present(&c).is_some(),
        _ => false,
    }
}

fn this_host() -> String {
    let raw = std::env::var("NIRUCTL_HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .unwrap_or_default();
    raw.trim().split('.').next().unwrap_or("").to_string()
}

/// ddcutil, or why not.
fn ddcutil_ready() -> Result<String> {
    ctl_brightness::ddcutil().ok_or_else(|| {
        "the monitor's inputs need ddcutil with access to /dev/i2c-* (nirux extras install ddc, then log in again)"
            .into()
    })
}

/// The I2C bus of the screen on CONNECTOR: ddcutil's DRM connector, else
/// the same model name.
fn bus_of(prog: &str, connector: &str, seen: &Seen) -> Result<u32> {
    let list = ctl_brightness::ddc_displays(prog);
    if let Some(d) = list.iter().find(|d| d.connector == connector) {
        return Ok(d.bus);
    }
    if let Some(model) = &seen.model {
        let same: Vec<_> = list.iter().filter(|d| &d.label == model).collect();
        if same.len() == 1 {
            return Ok(same[0].bus);
        }
    }
    Err(format!(
        "ddcutil does not reach {} on {connector} (is DDC/CI on in the monitor's menu?)",
        seen.describe()
    )
    .into())
}

fn ddc_args<'a>(bus: &'a str, extra: &'a [String], rest: &[&'a str]) -> Vec<&'a str> {
    let mut a: Vec<&str> = vec!["--bus", bus];
    a.extend(extra.iter().map(String::as_str));
    a.extend_from_slice(rest);
    a
}

fn switch(args: &[String]) -> Result<()> {
    let quiet = args.iter().any(|a| a == "--quiet");
    let target = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .ok_or(HELP)?
        .clone();
    let cfg = match kvm::load() {
        Ok(Some(c)) => c,
        Ok(None) if quiet => return Ok(()),
        Ok(None) => {
            return Err(format!("no {}; niructl kvm setup writes it", kvm::path().display()).into())
        }
        Err(e) if quiet => {
            eprintln!("niructl kvm: {e}");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    // A key press without the monitor does nothing, and says nothing.
    let Some((idx, connector, seen)) = present(&cfg) else {
        if quiet {
            return Ok(());
        }
        return Err("no monitor of kvm.toml is connected".into());
    };
    let m = &cfg.monitor[idx];
    let input = match target.parse::<u8>() {
        Ok(n) => m.input(n),
        Err(_) => m.input.iter().find(|i| i.host == target),
    };
    let Some(input) = input else {
        if quiet {
            return Ok(());
        }
        return Err(format!("{} has no input {target} in kvm.toml", m.label()).into());
    };
    let prog = ddcutil_ready()?;
    let bus = bus_of(&prog, &connector, &seen)?.to_string();
    let value = format!("0x{:02x}", input.value);
    // --noverify: the monitor leaves this computer at once, so reading the
    // value back would fail although the switch worked.
    let a = ddc_args(
        &bus,
        &m.ddcutil_args,
        &["--noverify", "setvcp", "60", &value],
    );
    ctl_brightness::ddc_run(&prog, &a, 8)
        .map_err(|e| format!("{} did not take input {value}: {e}", m.label()))?;
    if !quiet {
        println!(
            "{}: input {} ({value}), {}",
            m.label(),
            input.label(),
            if input.host.is_empty() {
                "-"
            } else {
                &input.host
            }
        );
    }
    Ok(())
}

fn list(json: bool) -> Result<()> {
    let cfg = kvm::load()?.unwrap_or_default();
    let screens = connected();
    let host = this_host();
    let modifiers = cfg.modifiers();
    if json {
        let monitors: Vec<serde_json::Value> = cfg
            .monitor
            .iter()
            .map(|m| {
                let conn = screens
                    .iter()
                    .find(|(_, s)| m.matches(s))
                    .map(|(c, _)| c.clone());
                serde_json::json!({
                    "name": m.label(),
                    "connected": conn.is_some(),
                    "connector": conn,
                    "inputs": m.input.iter().map(|i| serde_json::json!({
                        "key": i.key,
                        "keys": format!("{modifiers}+{}", i.key),
                        "value": i.value,
                        "label": i.label(),
                        "host": i.host,
                        "this_host": i.host == host,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({"file": kvm::path(), "modifiers": modifiers, "monitors": monitors})
        );
        return Ok(());
    }
    if cfg.monitor.is_empty() {
        println!(
            "No monitor with a KVM switch is set up ({}).",
            kvm::path().display()
        );
        println!("Run niructl kvm setup on each computer on the monitor (nirux kvm setup).");
        return Ok(());
    }
    for m in &cfg.monitor {
        let conn = screens
            .iter()
            .find(|(_, s)| m.matches(s))
            .map(|(c, _)| c.as_str());
        println!(
            "{}: {}",
            m.label(),
            match conn {
                Some(c) => format!("connected on {c}"),
                None => "not connected (its keys do nothing now)".into(),
            }
        );
        for i in &m.input {
            println!(
                "  {:<18} 0x{:02x}  {:<14} {}{}",
                bindings::key_label(&format!("{modifiers}+{}", i.key)),
                i.value,
                i.label(),
                if i.host.is_empty() { "-" } else { &i.host },
                if i.host == host {
                    "  (this computer)"
                } else {
                    ""
                }
            );
        }
    }
    Ok(())
}

fn setup(args: &[String]) -> Result<()> {
    let mut monitor: Option<String> = None;
    let mut explicit: Vec<Input> = Vec::new();
    let mut dry = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--monitor" => monitor = Some(it.next().ok_or(HELP)?.clone()),
            "--input" => explicit.push(kvm::parse_input_arg(it.next().ok_or(HELP)?)?),
            "--dry-run" => dry = true,
            _ => return Err(HELP.into()),
        }
    }
    let externals: Vec<(String, Seen)> = connected()
        .into_iter()
        .filter(|(c, _)| !display_auto::is_internal(c))
        .collect();
    let (connector, seen) = match &monitor {
        Some(want) => externals
            .iter()
            .find(|(c, _)| c == want)
            .cloned()
            .ok_or_else(|| format!("no external screen on {want}"))?,
        None => match externals.as_slice() {
            [one] => one.clone(),
            [] => return Err("no external screen with an EDID is connected".into()),
            many => {
                return Err(format!(
                    "several external screens ({}); choose one with --monitor CONNECTOR",
                    many.iter()
                        .map(|(c, s)| format!("{c}: {}", s.describe()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into())
            }
        },
    };
    let host = this_host();
    let old = kvm::load()?;
    let extra = old
        .as_ref()
        .and_then(|c| c.monitor.iter().find(|m| m.matches(&seen)))
        .map(|m| m.ddcutil_args.clone())
        .unwrap_or_default();
    let prog = ddcutil_ready()?;
    let bus = bus_of(&prog, &connector, &seen)?.to_string();
    println!(
        "Monitor: {} on {connector} (I2C bus {bus})",
        seen.describe()
    );
    let caps = ctl_brightness::ddc_run(&prog, &ddc_args(&bus, &extra, &["capabilities"]), 20)
        .map(|t| kvm::parse_capabilities(&t))
        .unwrap_or_default();
    if caps.is_empty() {
        println!("  The monitor lists no input values (VCP 0x60) in its capabilities.");
    } else {
        println!("  Inputs it lists (VCP 0x60):");
        for (v, name) in &caps {
            println!("    0x{v:02x}  {name}");
        }
    }
    let current = ctl_brightness::ddc_run(&prog, &ddc_args(&bus, &extra, &["getvcp", "60"]), 8)
        .ok()
        .and_then(|t| kvm::parse_getvcp(&t));
    match current {
        Some(v) => {
            println!(
                "  Input now: 0x{v:02x} ({}): this computer, {host}",
                kvm::input_name(v)
            );
            if !caps.is_empty() && !caps.iter().any(|(x, _)| *x == v) {
                // Some monitors list other values than the ones they report
                // and take: what the monitor says it is on wins.
                println!(
                    "  Note: the monitor reports 0x{v:02x}, which its list does not have. NIRUX uses the reported value;"
                );
                println!(
                    "  run setup on each computer so each input is the value the monitor itself reports there."
                );
            }
        }
        None => println!(
            "  The monitor did not say which input it is on; give it with --input N=VALUE:{host}"
        ),
    }
    if current.is_none() && explicit.is_empty() {
        return Err("nothing learned: no current input and no --input".into());
    }
    let next = kvm::merge(
        old,
        &Learned {
            seen: &seen,
            current,
            host: &host,
            explicit: &explicit,
        },
    );
    next.check()?;
    let m = next
        .monitor
        .iter()
        .find(|m| m.matches(&seen))
        .ok_or("the monitor went missing from the file")?;
    for i in &m.input {
        if m.input.iter().filter(|o| o.value == i.value).count() > 1 {
            println!(
                "  Note: 0x{:02x} is the input of more than one computer ({}); run setup on each of them again.",
                i.value,
                m.input
                    .iter()
                    .filter(|o| o.value == i.value)
                    .map(|o| o.host.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            break;
        }
    }
    let text = kvm::render(&next);
    if dry {
        print!("{text}");
        return Ok(());
    }
    let path = kvm::path();
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    if path.exists() {
        let _ = fs::copy(&path, path.with_extension("toml.bak"));
    }
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, &text)?;
    fs::rename(&tmp, &path)?;
    println!("Wrote {}:", path.display());
    let modifiers = next.modifiers();
    for i in &m.input {
        println!(
            "  {:<18} {} ({})",
            bindings::key_label(&format!("{modifiers}+{}", i.key)),
            if i.host.is_empty() { "-" } else { &i.host },
            i.label()
        );
    }
    let others: Vec<u16> = caps
        .iter()
        .map(|(v, _)| *v)
        .filter(|v| !m.input.iter().any(|i| i.value == *v))
        .collect();
    if !others.is_empty() {
        println!(
            "Run niructl kvm setup on the other computer while the monitor shows it, or add it here with --input N=VALUE:HOST ({} free).",
            others
                .iter()
                .map(|v| format!("0x{v:02x} {}", kvm::input_name(*v)))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    // The window manager takes the new keys at its next reload.
    if std::env::var_os("DISPLAY").is_some() {
        if let Ok(me) = std::env::current_exe() {
            let _ = std::process::Command::new(me)
                .arg("reload")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    Ok(())
}

pub(crate) fn command(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        None | Some("list") => list(args.iter().any(|a| a == "--json")),
        Some("switch") => switch(&args[1..]),
        Some("setup") => setup(&args[1..]),
        Some("-h" | "--help" | "help") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("niructl kvm: unknown command {other:?}\n{HELP}").into()),
    }
}
