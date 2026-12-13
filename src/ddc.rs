//! External screens' brightness over DDC/CI (`ddcutil`), NIRUWM 0.47.
//!
//! Opt-in: only when ddcutil is installed (`nirux extras` item `ddc`) and
//! this user can open `/dev/i2c-*`. ddcutil is slow (a detect takes
//! seconds), so the bus of each screen is found once and kept in
//! `$XDG_RUNTIME_DIR/niruwm/ddc-displays` until the connected screens
//! change; nothing here runs on a timer, only when asked.
//!
//! This file is the parsing and the cache format; niructl runs the program.

use std::path::{Path, PathBuf};

/// One screen ddcutil can reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DdcDisplay {
    /// The I2C bus (`/dev/i2c-N`).
    pub bus: u32,
    /// The DRM connector without the card (`DP-1`).
    pub connector: String,
    /// The monitor's model (`DELL U2720Q`).
    pub label: String,
}

/// The screens in `ddcutil detect --brief`; invalid and phantom displays
/// are left out.
pub fn parse_detect(text: &str) -> Vec<DdcDisplay> {
    let mut out = Vec::new();
    let mut current: Option<(Option<u32>, String, String)> = None;
    let flush = |c: Option<(Option<u32>, String, String)>, out: &mut Vec<DdcDisplay>| {
        if let Some((Some(bus), connector, label)) = c {
            let connector = if connector.is_empty() {
                format!("i2c-{bus}")
            } else {
                connector
            };
            let label = if label.is_empty() {
                "External screen".to_string()
            } else {
                label
            };
            out.push(DdcDisplay {
                bus,
                connector,
                label,
            });
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if !line.starts_with(char::is_whitespace) && !trimmed.is_empty() {
            flush(current.take(), &mut out);
            if trimmed.starts_with("Display ") {
                current = Some((None, String::new(), String::new()));
            }
            continue;
        }
        let Some(c) = current.as_mut() else { continue };
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "I2C bus" => {
                c.0 = value.rsplit('-').next().and_then(|n| n.trim().parse().ok());
            }
            "DRM connector" | "DRM_connector" => {
                // `card1-DP-1` is `DP-1`.
                c.1 = match value.split_once('-') {
                    Some((card, rest)) if card.starts_with("card") => rest.to_string(),
                    _ => value.to_string(),
                };
            }
            "Monitor" => {
                // `DEL:DELL U2720Q:SERIAL`.
                let parts: Vec<&str> = value.split(':').collect();
                c.2 = parts
                    .get(1)
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| value.to_string());
            }
            _ => {}
        }
    }
    flush(current.take(), &mut out);
    out
}

/// `(current, max)` from `ddcutil --brief getvcp 10` (`VCP 10 C 50 100`)
/// or the long form (`current value =    50, max value =   100`).
pub fn parse_getvcp(text: &str) -> Option<(u32, u32)> {
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let ["VCP", code, "C", cur, max, ..] = words.as_slice() {
            if code.trim_start_matches("0x").eq_ignore_ascii_case("10") {
                return Some((cur.parse().ok()?, max.parse().ok()?));
            }
        }
        if let Some(rest) = line.split("current value =").nth(1) {
            let cur = rest.split(',').next()?.trim().parse().ok()?;
            let max = line
                .split("max value =")
                .nth(1)?
                .trim()
                .trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse()
                .ok()?;
            return Some((cur, max));
        }
    }
    None
}

/// Percent from a raw value.
pub fn percent(cur: u32, max: u32) -> u32 {
    if max == 0 {
        return 0;
    }
    ((u64::from(cur) * 100 + u64::from(max) / 2) / u64::from(max)).min(100) as u32
}

/// The raw value for a percent.
pub fn raw(percent: u32, max: u32) -> u32 {
    ((u64::from(percent.min(100)) * u64::from(max) + 50) / 100) as u32
}

/// The cache: the screens it was made for, then one line per display.
pub fn cache_format(signature: &str, displays: &[DdcDisplay]) -> String {
    let mut out = format!("version=1\nscreens={signature}\n");
    for d in displays {
        out.push_str(&format!(
            "display={}\t{}\t{}\n",
            d.bus,
            d.connector,
            d.label.replace(['\t', '\n'], " ")
        ));
    }
    out
}

/// The cached displays if the cache was made for SIGNATURE.
pub fn cache_parse(text: &str, signature: &str) -> Option<Vec<DdcDisplay>> {
    let mut lines = text.lines();
    if lines.next()? != "version=1" {
        return None;
    }
    if lines.next()?.strip_prefix("screens=")? != signature {
        return None;
    }
    let mut out = Vec::new();
    for line in lines {
        let Some(rest) = line.strip_prefix("display=") else {
            continue;
        };
        let mut parts = rest.splitn(3, '\t');
        let bus = parts.next()?.parse().ok()?;
        let connector = parts.next()?.to_string();
        let label = parts.next().unwrap_or("").to_string();
        out.push(DdcDisplay {
            bus,
            connector,
            label,
        });
    }
    Some(out)
}

/// The cache file.
pub fn cache_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("niruwm/ddc-displays")
}

/// Whether this user can open an I2C device in DEV (normally `/dev`).
pub fn i2c_accessible(dev: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dev) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with("i2c-")
            && std::ffi::CString::new(e.path().as_os_str().as_encoded_bytes())
                .map(|p| {
                    // SAFETY: access(2) on a valid NUL-terminated path.
                    unsafe { libc::access(p.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
                })
                .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DETECT: &str = "Display 1
   I2C bus:  /dev/i2c-6
   DRM connector:           card1-DP-1
   Monitor:                 DEL:DELL U2720Q:ABC123

Invalid display
   I2C bus:  /dev/i2c-3
   DRM connector:           card1-eDP-1
   EDID synopsis:
      Mfg id:               BOE

Display 2
   I2C bus:  /dev/i2c-7
   DRM connector:           card1-HDMI-A-1
   Monitor:                 GSM:LG ULTRAGEAR:
";

    #[test]
    fn detect_finds_the_working_displays() {
        let d = parse_detect(DETECT);
        assert_eq!(
            d,
            vec![
                DdcDisplay {
                    bus: 6,
                    connector: "DP-1".into(),
                    label: "DELL U2720Q".into()
                },
                DdcDisplay {
                    bus: 7,
                    connector: "HDMI-A-1".into(),
                    label: "LG ULTRAGEAR".into()
                },
            ]
        );
        assert!(parse_detect("No displays found.\n").is_empty());
        assert!(parse_detect("").is_empty());
    }

    #[test]
    fn getvcp_short_and_long() {
        assert_eq!(parse_getvcp("VCP 10 C 50 100\n"), Some((50, 100)));
        assert_eq!(
            parse_getvcp("VCP code 0x10 (Brightness                    ): current value =    35, max value =   100\n"),
            Some((35, 100))
        );
        assert_eq!(parse_getvcp("VCP 10 ERR\n"), None);
        assert_eq!(percent(35, 70), 50);
        assert_eq!(raw(50, 70), 35);
        assert_eq!(percent(5, 0), 0);
    }

    #[test]
    fn the_cache_is_for_the_screens_it_was_made_for() {
        let d = parse_detect(DETECT);
        let text = cache_format("DP-1,HDMI-A-1,eDP-1", &d);
        assert_eq!(cache_parse(&text, "DP-1,HDMI-A-1,eDP-1"), Some(d));
        assert_eq!(cache_parse(&text, "eDP-1"), None);
        assert_eq!(cache_parse("", "x"), None);
        assert_eq!(cache_parse(&cache_format("", &[]), ""), Some(vec![]));
    }

    #[test]
    fn i2c_needs_an_openable_device() {
        let dir = std::env::temp_dir().join(format!("niruwm-ddc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!i2c_accessible(&dir));
        std::fs::write(dir.join("i2c-4"), b"").unwrap();
        assert!(i2c_accessible(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!i2c_accessible(&dir));
    }
}
