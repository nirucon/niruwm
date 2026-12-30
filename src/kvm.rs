//! The monitor's own KVM switch over DDC/CI (NIRUWM 0.57): one key per
//! input of a monitor that has several computers on it.
//!
//! `~/.config/niruwm/kvm.toml` maps a monitor, by the identity in its EDID,
//! to the values of its input select (VCP feature 0x60) and the computer on
//! each. `Super+Ctrl+Alt+N` (the `modifiers` plus the input's `key`) runs
//! `niructl kvm switch N --quiet`, which sets that input with ddcutil. The
//! keys are bound only when the file names a monitor, do nothing while it is
//! not connected, and the cheat sheet hides them then (`niructl keys`).
//!
//! The file is separate from `config.toml` on purpose: that file is shared
//! with NIRUBAR and NIRUX, which refuse tables they do not know.
//!
//! This file is the format, the parsing of ddcutil's answers and the key
//! table; niructl (`src/ctl/kvm.rs`) talks to the monitor.

#![allow(dead_code)] // shared by niruwm, niructl and niruidle; each uses a part

use crate::bindings::RawBinding;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The default keys: Super+Ctrl+Alt with the input's digit. Free in NIRUWM
/// (Super+Alt+N are the numbered scratchpads, Super+Ctrl+N the workspaces),
/// in NIRUX's registered keys and in the REAPER keys.
pub const DEFAULT_MODIFIERS: &str = "super+ctrl+alt";

/// The action a KVM key runs; `niructl keys` recognises it by this prefix.
pub const ACTION_PREFIX: &str = "shell niructl kvm switch ";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KvmConfig {
    /// The modifiers of the keys; the key is MODIFIERS+N.
    pub modifiers: String,
    pub monitor: Vec<Monitor>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Monitor {
    /// Words for messages (`Dell P3425WE`).
    pub name: String,
    /// The EDID identity: the three-letter maker is required, the rest must
    /// agree when both sides have it.
    pub manufacturer: String,
    pub product_code: Option<u16>,
    pub model: Option<String>,
    pub serial: Option<String>,
    /// Extra ddcutil options for a monitor that needs them, e.g.
    /// `["--i2c-source-addr=x50"]` or `["--sleep-multiplier", "2"]`.
    pub ddcutil_args: Vec<String>,
    pub input: Vec<Input>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    /// The digit of the key, 1 to 9.
    pub key: u8,
    /// The VCP 0x60 value of the input (`0x0f` DisplayPort 1, `0x11` HDMI 1,
    /// `0x1b` USB-C on Dell monitors).
    pub value: u16,
    /// The computer on that input.
    pub host: String,
    /// Words for the input (`USB-C`); the standard name of the value when
    /// empty.
    pub label: String,
}

/// What a connected screen's EDID says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub manufacturer: String,
    pub product_code: Option<u16>,
    pub model: Option<String>,
    pub serial: Option<String>,
}

impl Seen {
    /// From niructl's EDID decoder (`parse_edid`).
    pub fn from_json(v: &serde_json::Value) -> Option<Seen> {
        let text = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Some(Seen {
            manufacturer: text("manufacturer")?,
            product_code: v
                .get("product_code")
                .and_then(|x| x.as_u64())
                .and_then(|x| u16::try_from(x).ok()),
            model: text("model"),
            serial: text("serial"),
        })
    }

    /// `DELL P3425WE (serial ...1234)`.
    pub fn describe(&self) -> String {
        let name = match &self.model {
            Some(m) => m.clone(),
            None => match self.product_code {
                Some(c) => format!("{} {c:04X}", self.manufacturer),
                None => self.manufacturer.clone(),
            },
        };
        match &self.serial {
            Some(s) if s.len() > 4 => format!("{name} (serial …{})", &s[s.len() - 4..]),
            Some(s) => format!("{name} (serial {s})"),
            None => name,
        }
    }
}

impl Monitor {
    /// The same rule as the display profiles: maker must agree, product
    /// code and model when both have one; a saved serial needs the same
    /// serial, no saved serial matches any.
    pub fn matches(&self, seen: &Seen) -> bool {
        fn agree<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
        }
        self.manufacturer.eq_ignore_ascii_case(&seen.manufacturer)
            && agree(&self.product_code, &seen.product_code)
            && agree(&self.model, &seen.model)
            && match (&self.serial, &seen.serial) {
                (Some(a), Some(b)) => a == b,
                (Some(_), None) => false,
                (None, _) => true,
            }
    }

    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        self.model
            .clone()
            .unwrap_or_else(|| self.manufacturer.clone())
    }

    pub fn input(&self, key: u8) -> Option<&Input> {
        self.input.iter().find(|i| i.key == key)
    }
}

impl Input {
    pub fn label(&self) -> String {
        if self.label.trim().is_empty() {
            input_name(self.value)
        } else {
            self.label.trim().to_string()
        }
    }
}

impl KvmConfig {
    pub fn modifiers(&self) -> String {
        let m = self.modifiers.trim().trim_end_matches('+');
        if m.is_empty() {
            DEFAULT_MODIFIERS.to_string()
        } else {
            m.to_string()
        }
    }

    pub fn check(&self) -> Result<(), String> {
        let probe = format!("{}+1", self.modifiers());
        crate::bindings::parse_keys(&probe)
            .map_err(|e| format!("kvm.toml: modifiers = {:?}: {e}", self.modifiers))?;
        for m in &self.monitor {
            if m.manufacturer.trim().len() != 3 {
                return Err(format!(
                    "kvm.toml: monitor {:?} needs manufacturer = the three letters of its EDID (niructl kvm setup writes it)",
                    m.label()
                ));
            }
            let mut keys = Vec::new();
            for i in &m.input {
                if !(1..=9).contains(&i.key) {
                    return Err(format!(
                        "kvm.toml: {}: key must be 1 to 9, not {}",
                        m.label(),
                        i.key
                    ));
                }
                if keys.contains(&i.key) {
                    return Err(format!(
                        "kvm.toml: {}: key {} is there twice",
                        m.label(),
                        i.key
                    ));
                }
                keys.push(i.key);
            }
        }
        Ok(())
    }

    /// The keys for the file: one per input digit, the first monitor that
    /// names a digit gives its words. Nothing without a monitor.
    pub fn bindings(&self) -> Vec<RawBinding> {
        let modifiers = self.modifiers();
        let mut out: Vec<RawBinding> = Vec::new();
        let mut done: Vec<u8> = Vec::new();
        for m in &self.monitor {
            for i in &m.input {
                if done.contains(&i.key) {
                    continue;
                }
                done.push(i.key);
                out.push(RawBinding {
                    keys: format!("{modifiers}+{}", i.key),
                    action: format!("{ACTION_PREFIX}{} --quiet", i.key),
                    description: Some(format!(
                        "Monitor KVM: switch {} to {} ({})",
                        m.label(),
                        if i.host.is_empty() { "input" } else { &i.host },
                        i.label()
                    )),
                    mode: None,
                });
            }
        }
        out.sort_by_key(|b| b.keys.clone());
        out
    }
}

/// `$XDG_CONFIG_HOME/niruwm/kvm.toml`.
pub fn path() -> PathBuf {
    crate::config::directory().join("kvm.toml")
}

/// The file, or `None` when there is none. A broken file is an error for
/// niructl and no keys for the window manager.
pub fn load() -> Result<Option<KvmConfig>, String> {
    let p = path();
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    parse(&text).map(Some)
}

pub fn parse(text: &str) -> Result<KvmConfig, String> {
    let c: KvmConfig = toml::from_str(text).map_err(|e| format!("kvm.toml: {e}"))?;
    c.check()?;
    Ok(c)
}

/// The keys of the file in the user's config directory (none when absent
/// or broken).
pub fn configured_bindings() -> Vec<RawBinding> {
    match load() {
        Ok(Some(c)) => c.bindings(),
        Ok(None) => Vec::new(),
        Err(e) => {
            eprintln!("niruwm: {e}; the KVM keys are off until it is fixed");
            Vec::new()
        }
    }
}

/// The input number of an action `shell niructl kvm switch N --quiet`.
pub fn action_key(action: &str) -> Option<u8> {
    action
        .trim()
        .strip_prefix(ACTION_PREFIX)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// The MCCS names of the input values, and the USB-C value Dell uses.
pub fn input_name(value: u16) -> String {
    match value {
        0x01 => "VGA 1".into(),
        0x02 => "VGA 2".into(),
        0x03 => "DVI 1".into(),
        0x04 => "DVI 2".into(),
        0x05 => "Composite 1".into(),
        0x07 => "S-Video 1".into(),
        0x0c => "Component 1".into(),
        0x0f => "DisplayPort 1".into(),
        0x10 => "DisplayPort 2".into(),
        0x11 => "HDMI 1".into(),
        0x12 => "HDMI 2".into(),
        0x13 => "HDMI 3".into(),
        0x19 | 0x1b => "USB-C".into(),
        v => format!("input 0x{v:02x}"),
    }
}

fn hex(text: &str) -> Option<u16> {
    let t = text.trim().trim_end_matches([')', ',', ':']);
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .or_else(|| t.strip_prefix('x'))
        .unwrap_or(t);
    u16::from_str_radix(t, 16).ok()
}

/// A value as written in the file or on the command line: `0x1b`, `x1b`,
/// `1b` (hex, as ddcutil prints them) or a decimal with `d` (`27d`).
pub fn parse_value(text: &str) -> Option<u16> {
    let t = text.trim();
    if let Some(d) = t.strip_suffix('d') {
        return d.parse().ok();
    }
    hex(t)
}

/// The input values in `ddcutil capabilities`: the interpreted list under
/// `Feature: 60`, or else the raw `60(0F 11 1B)` of the capabilities
/// string. Names as ddcutil gives them (`DisplayPort-1`); its
/// "Unrecognized value" becomes the standard name.
pub fn parse_capabilities(text: &str) -> Vec<(u16, String)> {
    let mut out: Vec<(u16, String)> = Vec::new();
    let mut in_60 = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Feature:") {
            in_60 = rest
                .split_whitespace()
                .next()
                .is_some_and(|c| c.trim_start_matches("0x").eq_ignore_ascii_case("60"));
            continue;
        }
        if !in_60 || t.eq_ignore_ascii_case("Values:") || t.is_empty() {
            continue;
        }
        let Some((code, name)) = t.split_once(':') else {
            continue;
        };
        let Some(v) = hex(code) else { continue };
        if code.trim().len() > 4 {
            continue;
        }
        let name = name.trim();
        let name = if name.is_empty() || name.to_ascii_lowercase().contains("unrecognized") {
            input_name(v)
        } else {
            name.to_string()
        };
        if !out.iter().any(|(x, _)| *x == v) {
            out.push((v, name));
        }
    }
    if !out.is_empty() {
        return out;
    }
    // The raw string: vcp(... 60(0F 11 1B) ...).
    let lower = text.to_ascii_lowercase();
    let mut search = 0;
    while let Some(i) = lower[search..].find("60(") {
        let at = search + i;
        search = at + 3;
        // Only the code itself, not the end of another number (e.g. "160(").
        if at > 0 && lower.as_bytes()[at - 1].is_ascii_hexdigit() {
            continue;
        }
        let rest = &lower[at + 3..];
        let Some(end) = rest.find(')') else { break };
        for word in rest[..end].split_whitespace() {
            if let Some(v) = hex(word) {
                if !out.iter().any(|(x, _)| *x == v) {
                    out.push((v, input_name(v)));
                }
            }
        }
        break;
    }
    out
}

/// The current input in `ddcutil getvcp 60`: the brief `VCP 60 SNC x0f`
/// or the long `... (sl=0x0f)`. Only the low byte selects the input; some
/// monitors put something in the high byte.
pub fn parse_getvcp(text: &str) -> Option<u16> {
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let ["VCP", code, kind, value, ..] = words.as_slice() {
            if code.trim_start_matches("0x").eq_ignore_ascii_case("60") && kind.starts_with('S') {
                return hex(value).map(|v| v & 0xff);
            }
        }
        if let Some(rest) = line.split("sl=").nth(1) {
            return hex(rest.split([')', ',', ' ']).next()?).map(|v| v & 0xff);
        }
    }
    None
}

/// The file as text, with comments, the values in hex.
pub fn render(c: &KvmConfig) -> String {
    fn q(s: &str) -> String {
        toml::Value::String(s.to_string()).to_string()
    }
    let mut out = String::from(
        "# NIRUWM: the monitor's own KVM switch over DDC/CI (niructl kvm, nirux kvm).\n\
         # MODIFIERS+KEY switches the monitor to that input; the keys work, and show in\n\
         # the cheat sheet, only while the monitor is connected. Written by\n\
         # `niructl kvm setup`; edit freely. Values are VCP 0x60 input values.\n\n",
    );
    out.push_str(&format!("modifiers = {}\n", q(&c.modifiers())));
    for m in &c.monitor {
        out.push_str("\n[[monitor]]\n");
        out.push_str(&format!("name = {}\n", q(&m.name)));
        out.push_str(&format!("manufacturer = {}\n", q(&m.manufacturer)));
        if let Some(code) = m.product_code {
            out.push_str(&format!("product_code = 0x{code:04x}\n"));
        }
        if let Some(model) = &m.model {
            out.push_str(&format!("model = {}\n", q(model)));
        }
        if let Some(serial) = &m.serial {
            out.push_str(&format!("serial = {}\n", q(serial)));
        }
        if !m.ddcutil_args.is_empty() {
            let args: Vec<String> = m.ddcutil_args.iter().map(|a| q(a)).collect();
            out.push_str(&format!("ddcutil_args = [{}]\n", args.join(", ")));
        }
        let mut inputs = m.input.clone();
        inputs.sort_by_key(|i| i.key);
        for i in &inputs {
            out.push_str("\n[[monitor.input]]\n");
            out.push_str(&format!("key = {}\n", i.key));
            out.push_str(&format!("value = 0x{:02x}\n", i.value));
            out.push_str(&format!("host = {}\n", q(&i.host)));
            out.push_str(&format!("label = {}\n", q(&i.label)));
        }
    }
    out
}

/// What `niructl kvm setup` learned on this computer.
pub struct Learned<'a> {
    pub seen: &'a Seen,
    /// The monitor's input now: the one this computer is on.
    pub current: Option<u16>,
    pub host: &'a str,
    /// `--input N=VALUE[:HOST]` from the command line.
    pub explicit: &'a [Input],
}

/// The file after setup: the monitor's entry (made when missing), this
/// computer on the input it is on now (its key kept, else the first free
/// one), then the explicit inputs replacing the same keys.
pub fn merge(old: Option<KvmConfig>, l: &Learned) -> KvmConfig {
    let mut c = old.unwrap_or_default();
    let idx = match c.monitor.iter().position(|m| m.matches(l.seen)) {
        Some(i) => i,
        None => {
            c.monitor.push(Monitor {
                name: l.seen.model.clone().unwrap_or_default(),
                manufacturer: l.seen.manufacturer.clone(),
                product_code: l.seen.product_code,
                model: l.seen.model.clone(),
                serial: l.seen.serial.clone(),
                ddcutil_args: Vec::new(),
                input: Vec::new(),
            });
            c.monitor.len() - 1
        }
    };
    let m = &mut c.monitor[idx];
    if let Some(value) = l.current {
        if !l.host.is_empty() {
            match m.input.iter_mut().find(|i| i.host == l.host) {
                Some(i) => i.value = value,
                None => {
                    let key = (1..=9)
                        .find(|k| !m.input.iter().any(|i| i.key == *k))
                        .unwrap_or(9);
                    m.input.push(Input {
                        key,
                        value,
                        host: l.host.to_string(),
                        label: String::new(),
                    });
                }
            }
        }
    }
    for e in l.explicit {
        m.input.retain(|i| i.key != e.key);
        m.input.push(e.clone());
    }
    m.input.sort_by_key(|i| i.key);
    c
}

/// `N=VALUE[:HOST[:LABEL]]` of `--input`.
pub fn parse_input_arg(text: &str) -> Result<Input, String> {
    let bad = || format!("--input {text:?}: use KEY=VALUE[:HOST[:LABEL]], e.g. 2=0x0f:othala");
    let (key, rest) = text.split_once('=').ok_or_else(bad)?;
    let key: u8 = key.trim().parse().map_err(|_| bad())?;
    if !(1..=9).contains(&key) {
        return Err(bad());
    }
    let mut parts = rest.splitn(3, ':');
    let value = parse_value(parts.next().unwrap_or("")).ok_or_else(bad)?;
    Ok(Input {
        key,
        value,
        host: parts.next().unwrap_or("").trim().to_string(),
        label: parts.next().unwrap_or("").trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dell() -> Seen {
        Seen {
            manufacturer: "DEL".into(),
            product_code: Some(0x42ab),
            model: Some("DELL P3425WE".into()),
            serial: Some("TESTSERIAL1".into()),
        }
    }

    const CAPS: &str = "Model: DELL P3425WE
MCCS version: 2.1
VCP Features:
   Feature: 10 (Brightness)
   Feature: 60 (Input Source)
      Values:
         0f: DisplayPort-1
         11: HDMI-1
         1b: Unrecognized value
   Feature: 62 (Audio speaker volume)
";

    #[test]
    fn capabilities_list_the_inputs_with_names() {
        assert_eq!(
            parse_capabilities(CAPS),
            vec![
                (0x0f, "DisplayPort-1".into()),
                (0x11, "HDMI-1".into()),
                (0x1b, "USB-C".into())
            ]
        );
        let raw = "Unparsed capabilities string: (prot(monitor)type(LCD)model(P3425WE)cmds(01 02 03 07 0C E3 F3)vcp(02 04 05 08 10 12 14(05 08 0B 0C) 16 18 1A 52 60( 0F 11 1B) AA(01 02) AC AE B2 B6 C6 C8 C9 D6(01 04 05) DC(00 03 05) DF E0 E1 E2(00 1D 22 20 0E 12 14 23 24 27) F0(0C) F1 F2 FD)mccs_ver(2.1))";
        assert_eq!(
            parse_capabilities(raw)
                .iter()
                .map(|(v, _)| *v)
                .collect::<Vec<_>>(),
            vec![0x0f, 0x11, 0x1b]
        );
        assert!(parse_capabilities("VCP Features:\n   Feature: 10 (Brightness)\n").is_empty());
        assert!(parse_capabilities("").is_empty());
    }

    #[test]
    fn getvcp_brief_long_and_a_high_byte() {
        assert_eq!(parse_getvcp("VCP 60 SNC x0f\n"), Some(0x0f));
        assert_eq!(parse_getvcp("VCP 60 SNC x1b\n"), Some(0x1b));
        assert_eq!(
            parse_getvcp(
                "VCP code 0x60 (Input Source                  ): DisplayPort-1 (sl=0x0f)\n"
            ),
            Some(0x0f)
        );
        assert_eq!(
            parse_getvcp("VCP code 0x60 (Input Source ): Unrecognized value (sh=0x01, sl=0x1b)\n"),
            Some(0x1b)
        );
        assert_eq!(parse_getvcp("VCP 60 SNC x0f0f\n"), Some(0x0f));
        assert_eq!(parse_getvcp("VCP 60 ERR\n"), None);
        assert_eq!(parse_getvcp(""), None);
    }

    #[test]
    fn values_in_every_spelling() {
        assert_eq!(parse_value("0x1b"), Some(0x1b));
        assert_eq!(parse_value("x0F"), Some(0x0f));
        assert_eq!(parse_value("11"), Some(0x11));
        assert_eq!(parse_value("27d"), Some(27));
        assert_eq!(parse_value("zz"), None);
        assert_eq!(input_name(0x0f), "DisplayPort 1");
        assert_eq!(input_name(0x1b), "USB-C");
        assert_eq!(input_name(0x99), "input 0x99");
    }

    #[test]
    fn identity_matching_follows_the_display_profiles() {
        let m = Monitor {
            manufacturer: "DEL".into(),
            model: Some("DELL P3425WE".into()),
            serial: Some("TESTSERIAL1".into()),
            ..Default::default()
        };
        assert!(m.matches(&dell()));
        let mut other = dell();
        other.serial = Some("OTHER".into());
        assert!(!m.matches(&other), "another unit of the same model");
        other.serial = None;
        assert!(!m.matches(&other), "a saved serial needs one");
        let any = Monitor {
            manufacturer: "DEL".into(),
            model: Some("DELL P3425WE".into()),
            ..Default::default()
        };
        assert!(any.matches(&other) && any.matches(&dell()));
        let hp = Seen {
            manufacturer: "HPN".into(),
            model: Some("HP E24".into()),
            ..Default::default()
        };
        assert!(!any.matches(&hp));
    }

    #[test]
    fn the_file_round_trips_and_makes_the_keys() {
        let text = r#"
[[monitor]]
name = "Dell P3425WE"
manufacturer = "DEL"
model = "DELL P3425WE"
[[monitor.input]]
key = 1
value = 0x1b
host = "void3"
label = "USB-C"
[[monitor.input]]
key = 2
value = 0x0f
host = "othala"
"#;
        let c = parse(text).unwrap();
        assert_eq!(c.modifiers(), "super+ctrl+alt");
        let keys = c.bindings();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].keys, "super+ctrl+alt+1");
        assert_eq!(keys[0].action, "shell niructl kvm switch 1 --quiet");
        assert_eq!(
            keys[1].description.as_deref(),
            Some("Monitor KVM: switch Dell P3425WE to othala (DisplayPort 1)")
        );
        assert_eq!(action_key(&keys[1].action), Some(2));
        assert_eq!(action_key("shell niructl kvm list"), None);
        let back = parse(&render(&c)).unwrap();
        assert_eq!(back.monitor, c.monitor);
        assert!(render(&c).contains("value = 0x1b"));
        assert!(KvmConfig::default().bindings().is_empty());
        let own = parse("modifiers = \"super+alt\"\n[[monitor]]\nmanufacturer = \"DEL\"\n[[monitor.input]]\nkey = 2\nvalue = 0x0f\n").unwrap();
        assert_eq!(own.bindings()[0].keys, "super+alt+2");
    }

    #[test]
    fn broken_files_are_refused_with_a_reason() {
        assert!(parse(
            "[[monitor]]\nmanufacturer = \"DEL\"\n[[monitor.input]]\nkey = 0\nvalue = 1\n"
        )
        .unwrap_err()
        .contains("1 to 9"));
        assert!(parse("[[monitor]]\nmanufacturer = \"DEL\"\n[[monitor.input]]\nkey = 1\nvalue = 1\n[[monitor.input]]\nkey = 1\nvalue = 2\n")
            .unwrap_err()
            .contains("twice"));
        assert!(parse("[[monitor]]\nname = \"x\"\n")
            .unwrap_err()
            .contains("manufacturer"));
        assert!(parse("modifiers = \"hyperdrive\"\n").is_err());
        assert!(parse("colour = 1\n").is_err());
    }

    #[test]
    fn setup_learns_each_computer_and_keeps_the_rest() {
        let seen = dell();
        // void3 first: the monitor shows USB-C (0x1b) while void3 runs setup.
        let a = merge(
            None,
            &Learned {
                seen: &seen,
                current: Some(0x1b),
                host: "void3",
                explicit: &[],
            },
        );
        assert_eq!(a.monitor.len(), 1);
        assert_eq!(a.monitor[0].input[0].key, 1);
        assert_eq!(a.monitor[0].input[0].host, "void3");
        assert_eq!(a.monitor[0].serial.as_deref(), Some("TESTSERIAL1"));
        // othala next, on DisplayPort: key 2.
        let b = merge(
            Some(a.clone()),
            &Learned {
                seen: &seen,
                current: Some(0x0f),
                host: "othala",
                explicit: &[],
            },
        );
        let m = &b.monitor[0];
        assert_eq!(m.input(1).unwrap().host, "void3");
        assert_eq!(m.input(2).unwrap().host, "othala");
        assert_eq!(m.input(2).unwrap().value, 0x0f);
        // The monitor reports another value on void3 later: void3's own
        // entry moves, its key stays.
        let c = merge(
            Some(b.clone()),
            &Learned {
                seen: &seen,
                current: Some(0x19),
                host: "void3",
                explicit: &[],
            },
        );
        assert_eq!(c.monitor[0].input(1).unwrap().value, 0x19);
        // Explicit inputs replace the same key.
        let d = merge(
            Some(c),
            &Learned {
                seen: &seen,
                current: None,
                host: "void3",
                explicit: &[parse_input_arg("2=0x10:othala:DP 2").unwrap()],
            },
        );
        assert_eq!(d.monitor[0].input(2).unwrap().value, 0x10);
        assert_eq!(d.monitor[0].input(2).unwrap().label, "DP 2");
        assert!(parse_input_arg("0=0x0f").is_err());
        assert!(parse_input_arg("1").is_err());
        assert_eq!(parse_input_arg("3=11").unwrap().value, 0x11);
    }
}
