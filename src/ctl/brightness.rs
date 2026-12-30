//! `niructl brightness list|set|up|down` for every screen (NIRUWM 0.47):
//! the built-in panel through the backlight, as before, and external
//! screens over DDC/CI when ddcutil is installed and allowed (see
//! `src/ddc.rs`). Without `--display` the built-in path is unchanged.

use super::*;
use crate::desktop_mode::Display;

/// `ddcutil` when it is installed and this user can open an I2C device.
pub(crate) fn ddcutil() -> Option<String> {
    let prog = program("ddcutil")?;
    let dev = std::env::var_os("NIRUCTL_DEV_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/dev"));
    ddc::i2c_accessible(&dev).then_some(prog)
}

pub(crate) fn ddc_run(prog: &str, args: &[&str], secs: u64) -> Result<String> {
    let mut all: Vec<String> = vec!["--sleep-multiplier".into(), "0.5".into()];
    all.extend(args.iter().map(|a| a.to_string()));
    provider_query_for(prog, &all, Duration::from_secs(secs))
}

/// The connected RandR outputs, sorted: the screens the cache is for.
fn connected_outputs() -> Vec<String> {
    let Ok((c, screen)) = x11rb::connect(None) else {
        return Vec::new();
    };
    let root = c.setup().roots[screen].root;
    let Ok(Ok(res)) = c
        .randr_get_screen_resources_current(root)
        .map(|r| r.reply())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for o in res.outputs {
        if let Ok(Ok(info)) = c
            .randr_get_output_info(o, res.config_timestamp)
            .map(|r| r.reply())
        {
            if info.connection == x11rb::protocol::randr::Connection::CONNECTED {
                out.push(String::from_utf8_lossy(&info.name).into_owned());
            }
        }
    }
    out.sort();
    out
}

/// The screens ddcutil reaches: from the cache while the same screens are
/// connected, else one `ddcutil detect`.
pub(crate) fn ddc_displays(prog: &str) -> Vec<ddc::DdcDisplay> {
    let signature = connected_outputs().join(",");
    let path = ddc::cache_path();
    if let Some(list) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| ddc::cache_parse(&t, &signature))
    {
        return list;
    }
    let Ok(text) = ddc_run(prog, &["detect", "--brief"], 20) else {
        return Vec::new();
    };
    let list = ddc::parse_detect(&text);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, ddc::cache_format(&signature, &list));
    list
}

fn ddc_get(prog: &str, bus: u32) -> Option<(u32, u32)> {
    let bus = bus.to_string();
    let text = ddc_run(prog, &["--bus", &bus, "--brief", "getvcp", "10"], 6).ok()?;
    ddc::parse_getvcp(&text)
}

fn ddc_set(prog: &str, bus: u32, percent: u32) -> Result<()> {
    let max = ddc_get(prog, bus).map(|(_, m)| m).unwrap_or(100);
    let busw = bus.to_string();
    let value = ddc::raw(percent, max).to_string();
    ddc_run(prog, &["--bus", &busw, "setvcp", "10", &value], 6)?;
    Ok(())
}

/// The built-in panel's connector: the connected eDP, LVDS or DSI output.
fn panel_name(device: &backlight::Device) -> String {
    connected_outputs()
        .into_iter()
        .find(|o| {
            let u = o.to_ascii_uppercase();
            u.starts_with("EDP") || u.starts_with("LVDS") || u.starts_with("DSI")
        })
        .unwrap_or_else(|| device.name.clone())
}

/// Every screen with a brightness. DDC screens are asked only with
/// `with_ddc` (it takes a moment per screen).
pub(crate) fn displays(with_ddc: bool) -> Vec<Display> {
    let cfg = Config::load().unwrap_or_default();
    let mut out = Vec::new();
    let panel = backlight::find(&backlight::class_dir(), &cfg.brightness.device);
    let panel_conn = panel.as_ref().map(panel_name);
    if let (Some(device), Some(name)) = (&panel, &panel_conn) {
        out.push(Display {
            name: name.clone(),
            kind: "backlight".into(),
            percent: backlight::percent(
                device.raw,
                device.max,
                cfg.brightness.dim_below_floor,
                backlight::read_dim(),
            ),
            label: "Built-in".into(),
        });
    }
    if with_ddc {
        if let Some(prog) = ddcutil() {
            for d in ddc_displays(&prog) {
                if Some(&d.connector) == panel_conn.as_ref() {
                    continue;
                }
                if let Some((cur, max)) = ddc_get(&prog, d.bus) {
                    out.push(Display {
                        name: d.connector,
                        kind: "ddc".into(),
                        percent: ddc::percent(cur, max),
                        label: d.label,
                    });
                }
            }
        }
    }
    out
}

/// Set the built-in panel to PERCENT without an OSD.
pub(crate) fn panel_set(percent: u32) -> Result<()> {
    let cfg = Config::load().unwrap_or_default();
    let device = backlight::find(&backlight::class_dir(), &cfg.brightness.device)
        .ok_or("no backlight device is available")?;
    let mut next = backlight::level(percent.min(100), device.max, cfg.brightness.dim_below_floor);
    if next.dim < 0.999 && !can_dim() {
        next.dim = 1.0;
    }
    write_backlight(&device, next.raw)?;
    if (next.dim - backlight::read_dim()).abs() >= 0.001 {
        set_dim(&cfg, next.dim)?;
    }
    Ok(())
}

/// Set one screen (by its name in `brightness list`) to PERCENT.
pub(crate) fn set_display(name: &str, percent: u32) -> Result<()> {
    let cfg = Config::load().unwrap_or_default();
    if let Some(device) = backlight::find(&backlight::class_dir(), &cfg.brightness.device) {
        if panel_name(&device) == name || device.name == name {
            return panel_set(percent);
        }
    }
    let prog = ddcutil().ok_or_else(|| format!("no screen {name:?} with a brightness"))?;
    let d = ddc_displays(&prog)
        .into_iter()
        .find(|d| d.connector == name)
        .ok_or_else(|| format!("no screen {name:?} with a brightness"))?;
    ddc_set(&prog, d.bus, percent)
}

fn display_arg(args: &[String]) -> Option<String> {
    let i = args.iter().position(|a| a == "--display")?;
    args.get(i + 1).cloned()
}

/// The `list` form and the `--display` forms; `None` leaves the call to
/// the built-in panel's code.
pub(crate) fn command(args: &[String]) -> Option<Result<()>> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    if action == "list" {
        let list = displays(true);
        if args.iter().any(|a| a == "--json") {
            let json: Vec<serde_json::Value> = list
                .iter()
                .map(|d| {
                    serde_json::json!({
                        "name": d.name,
                        "kind": d.kind,
                        "percent": d.percent,
                        "label": d.label,
                    })
                })
                .collect();
            println!("{}", serde_json::Value::Array(json));
        } else if list.is_empty() {
            println!("No screen with a brightness control.");
        } else {
            for d in &list {
                println!(
                    "{:<12} {:<9} {:>3}%  {}",
                    d.name, d.kind, d.percent, d.label
                );
            }
        }
        return Some(Ok(()));
    }
    let display = display_arg(args)?;
    Some((|| -> Result<()> {
        let list = displays(true);
        let targets: Vec<&Display> = if display == "all" {
            list.iter().collect()
        } else {
            let one: Vec<&Display> = list.iter().filter(|d| d.name == display).collect();
            if one.is_empty() {
                return Err(format!(
                    "no screen {display:?}; the screens are: {}",
                    list.iter()
                        .map(|d| d.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
            one
        };
        let step = Config::load()
            .map(|c| c.brightness.step)
            .unwrap_or(5)
            .clamp(1, 50) as i64;
        for d in targets {
            let value = match action {
                "set" => {
                    let v: u32 = args
                        .get(1)
                        .ok_or("brightness set needs a percentage")?
                        .trim_end_matches('%')
                        .parse()
                        .map_err(|_| "brightness set: not a number")?;
                    if v > 100 {
                        return Err("brightness set: use 0..100".into());
                    }
                    v
                }
                "up" => (i64::from(d.percent) + step).clamp(0, 100) as u32,
                "down" => (i64::from(d.percent) - step).clamp(0, 100) as u32,
                _ => return Err("brightness --display works with set N, up and down".into()),
            };
            if d.kind == "backlight" {
                // The panel keeps its own steps on the eye scale.
                match action {
                    "set" => panel_set(value)?,
                    _ => brightness(&[action.to_string()])?,
                }
            } else {
                set_display(&d.name, value)?;
            }
            println!("{} {}%", d.name, value);
        }
        Ok(())
    })())
}
