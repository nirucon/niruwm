//! Studio (DAW) mode: `niructl studio on|off|toggle|status`.
//!
//! One switch for recording sessions. While it is on:
//! - the screen saver, idle lock and display-off wait (NIRUIDLE honours the
//!   session-scoped root property `_NIRU_IDLE_INHIBIT`); with `[studio]
//!   idle = false` the lock and display-off come as usual, but NIRUIDLE
//!   0.61 still shows a plain blank instead of the animated screensaver
//!   (`[studio] screensaver`, also while only the shield is on),
//! - Do Not Disturb is on (no popups, no notification sounds),
//! - the compositor (picom) of this display is stopped,
//! - the power profile is the configured one (`performance` on AC power;
//!   on battery `power_profile_battery`, which keeps it by default and asks
//!   once, in a notification, for the charger; plugged in while studio mode
//!   is on, the session daemon switches to `performance` then),
//! - the PipeWire graph quantum (buffer) is forced (`clock.force-quantum`,
//!   256 by default) and, if configured, the sample rate (`clock.force-rate`).
//!
//! NIRUWM never touches the CPU governor or USB power: reaper-suite owns
//! those (a governor service, and a udev rule that keeps USB audio
//! interfaces awake). `on` and `status` only say when they are missing.
//!
//! Turning it off puts back exactly what it changed, item by item, and leaves
//! alone anything the user changed in the meantime.
//!
//! While it is on, the session daemon (`niructl session`) also watches
//! PipeWire for xruns (`pw-top -b`) and gives buffer advice when they repeat
//! (see `XrunWatch`).
//!
//! All state lives on the X root window, never in a file: `_NIRUWM_STUDIO`
//! ("on"/"off", published "off" by NIRUWM 0.20 so its presence means the
//! session supports studio mode) and `_NIRUWM_STUDIO_SAVED` (what was
//! changed and how to undo it). Root properties survive a window manager
//! crash and restart, and vanish with the X server, so the mode is per
//! session and the idle inhibition can never outlive a logout. The session
//! script runs `niructl studio off --session-end` on logout to put DND and the
//! power profile back.

use crate::config::{Config, Result, StudioConfig};
use nirux_ipc::{prop, Prop};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

// The names come from the NIRUX registry (nirux-ipc); they never change.
pub const SWITCH: Prop = prop::STUDIO;
pub const SAVED: Prop = prop::STUDIO_SAVED;
/// Session-scoped idle inhibition read by NIRUIDLE 0.20; the value names who
/// holds it.
pub const IDLE_INHIBIT: Prop = prop::IDLE_INHIBIT;
/// Published by NIRUIDLE 0.20: the features of the running idle daemon.
pub const IDLE_FEATURES: Prop = prop::IDLE_FEATURES;
const HOLDER: &str = "studio";

/// What studio mode changed, and what to put back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// Turned on because a DAW window appeared (`[studio] auto_enable`).
    pub auto: bool,
    /// The idle inhibition property was set by studio mode.
    pub idle: bool,
    /// DND was off and studio mode turned it on.
    pub dnd: bool,
    /// picom was running and studio mode stopped it; its command line.
    pub picom: Option<Vec<String>>,
    /// `(previous, selected)` power profiles, when studio mode changed it.
    pub power: Option<(String, String)>,
    /// Studio mode found the laptop on battery and left the profile alone:
    /// the AC profile is to be selected once the charger is plugged in.
    pub power_wait: bool,
    /// `(previous, forced)` PipeWire `clock.force-quantum`, when studio mode
    /// changed it ("0" is PipeWire's own choice).
    pub quantum: Option<(String, String)>,
    /// `(previous, forced)` PipeWire `clock.force-rate`.
    pub rate: Option<(String, String)>,
    /// 0.59 buffer: who chose the forced buffer now ("studio" when studio
    /// mode's own record size, "you" by hand, else the program, such as
    /// "nirudaw"), and which size it is ("record", "play" or "").
    pub buffer_by: String,
    pub buffer_kind: String,
    /// The buffer is held for a recording: another program's request
    /// is refused until the holder lets go (by hand always wins).
    pub buffer_rec: bool,
    /// 0.59.1: the holding program's process (0: not known). A holder
    /// that is gone holds nothing: the session daemon gives studio mode
    /// its size back within a few seconds, and a request no longer waits
    /// for it.
    pub buffer_pid: u32,
    /// 0.60 rate: `(previous, forced)` PipeWire `clock.force-rate` while a
    /// program holds the buffer with its project's rate
    /// (`NIRUX_BUFFER_RATE`), and that program. Put back when it lets go,
    /// is gone, or studio mode turns off.
    pub held_rate: Option<(String, String)>,
    pub held_rate_by: String,
    /// Short notes about items that were skipped, for `status`.
    pub notes: Vec<String>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

impl Saved {
    /// `key=value` lines; the command line is hex so any byte survives.
    pub fn format(&self) -> String {
        let mut out = String::from("version=1\n");
        out.push_str(&format!("auto={}\n", u8::from(self.auto)));
        out.push_str(&format!("idle={}\n", u8::from(self.idle)));
        out.push_str(&format!("dnd={}\n", u8::from(self.dnd)));
        if self.power_wait {
            out.push_str("power_wait=1\n");
        }
        if let Some(argv) = &self.picom {
            out.push_str(&format!("picom={}\n", hex(argv.join("\0").as_bytes())));
        }
        if let Some((before, now)) = &self.power {
            out.push_str(&format!(
                "power_prev={}\npower_set={}\n",
                clean(before),
                clean(now)
            ));
        }
        if let Some((before, now)) = &self.quantum {
            out.push_str(&format!(
                "quantum_prev={}\nquantum_set={}\n",
                clean(before),
                clean(now)
            ));
        }
        if let Some((before, now)) = &self.rate {
            out.push_str(&format!(
                "rate_prev={}\nrate_set={}\n",
                clean(before),
                clean(now)
            ));
        }
        if !self.buffer_by.is_empty() {
            out.push_str(&format!("buffer_by={}\n", clean(&self.buffer_by)));
        }
        if !self.buffer_kind.is_empty() {
            out.push_str(&format!("buffer_kind={}\n", clean(&self.buffer_kind)));
        }
        if self.buffer_rec {
            out.push_str("buffer_rec=1\n");
        }
        if self.buffer_pid != 0 {
            out.push_str(&format!("buffer_pid={}\n", self.buffer_pid));
        }
        if let Some((before, now)) = &self.held_rate {
            out.push_str(&format!(
                "held_rate_prev={}\nheld_rate_set={}\nheld_rate_by={}\n",
                clean(before),
                clean(now),
                clean(&self.held_rate_by)
            ));
        }
        for note in &self.notes {
            out.push_str(&format!("note={}\n", clean(note)));
        }
        out
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut saved = Saved::default();
        let mut version = false;
        let mut prev = None;
        let mut set = None;
        let mut pairs: [(Option<String>, Option<String>); 2] = Default::default();
        let mut held: (Option<String>, Option<String>) = Default::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "version" => version = value == "1",
                "auto" => saved.auto = value == "1",
                "idle" => saved.idle = value == "1",
                "dnd" => saved.dnd = value == "1",
                "power_wait" => saved.power_wait = value == "1",
                "picom" => {
                    let bytes = unhex(value)?;
                    let text = String::from_utf8(bytes).ok()?;
                    let argv: Vec<String> = text.split('\0').map(str::to_string).collect();
                    if argv.first().is_some_and(|a| !a.is_empty()) {
                        saved.picom = Some(argv);
                    }
                }
                "power_prev" => prev = Some(value.to_string()),
                "power_set" => set = Some(value.to_string()),
                "quantum_prev" => pairs[0].0 = Some(value.to_string()),
                "quantum_set" => pairs[0].1 = Some(value.to_string()),
                "rate_prev" => pairs[1].0 = Some(value.to_string()),
                "rate_set" => pairs[1].1 = Some(value.to_string()),
                "note" => saved.notes.push(value.to_string()),
                "buffer_by" => saved.buffer_by = value.to_string(),
                "buffer_kind" => saved.buffer_kind = value.to_string(),
                "buffer_rec" => saved.buffer_rec = value == "1",
                "buffer_pid" => saved.buffer_pid = value.parse().unwrap_or(0),
                "held_rate_prev" => held.0 = Some(value.to_string()),
                "held_rate_set" => held.1 = Some(value.to_string()),
                "held_rate_by" => saved.held_rate_by = value.to_string(),
                _ => {}
            }
        }
        if let (Some(prev), Some(set)) = (prev, set) {
            if !prev.is_empty() && !set.is_empty() {
                saved.power = Some((prev, set));
            }
        }
        let [quantum, rate] = pairs;
        let pair = |p: (Option<String>, Option<String>)| match p {
            (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => Some((a, b)),
            _ => None,
        };
        saved.quantum = pair(quantum);
        saved.rate = pair(rate);
        saved.held_rate = pair(held);
        if saved.held_rate.is_none() {
            saved.held_rate_by.clear();
        }
        version.then_some(saved)
    }
}

/// PipeWire's `settings` metadata keys that studio mode forces.
pub const FORCE_QUANTUM: &str = "clock.force-quantum";
pub const FORCE_RATE: &str = "clock.force-rate";
/// 0.59 buffer: the quantum studio mode forced, kept in PipeWire's
/// settings next to it. A force-quantum equal to it when studio mode turns
/// on is a leftover of an earlier studio session (a crash, a logout that
/// never ran `studio off`), not someone's choice: it is put back to
/// PipeWire's own at the end instead of staying forever.
pub const MARK_QUANTUM: &str = "nirux.studio.quantum";

/// `key, value` pairs from `pw-metadata -n settings` output, whose lines look
/// like `update: id:0 key:'clock.force-quantum' value:'0' type:''`.
pub fn parse_pw_metadata(text: &str) -> Vec<(String, String)> {
    let quoted = |line: &str, field: &str| -> Option<String> {
        let start = line.find(field)? + field.len();
        let rest = &line[start..];
        let end = rest.find('\'')?;
        Some(rest[..end].to_string())
    };
    text.lines()
        .filter(|l| l.contains("id:0 "))
        .filter_map(|l| Some((quoted(l, "key:'")?, quoted(l, "value:'")?)))
        .collect()
}

fn pw_value(pairs: &[(String, String)], key: &str) -> String {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "0".into())
}

/// The reaper-suite services that keep the CPU governor at performance
/// (permanently, or while REAPER runs), under `root` (`/`).
const GOVERNOR_SERVICES: &[&str] = &[
    "etc/systemd/system/cpu-performance.service",
    "etc/systemd/system/reaper-performance.service",
    "etc/sv/reaper-governor",
    "var/service/reaper-governor",
];

/// Notes about what studio mode leaves to reaper-suite: the CPU governor
/// service, and USB audio interfaces that may still autosuspend. `sysfs` is
/// `/sys` and `root` is `/` outside tests.
pub fn hardware_notes(sysfs: &Path, root: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(found) = GOVERNOR_SERVICES.iter().find(|p| root.join(p).exists()) {
        let name = Path::new(found)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        notes.push(format!("CPU governor: kept by reaper-suite ({name})"));
    }
    let devices = sysfs.join("bus/usb/devices");
    let mut names: Vec<String> = std::fs::read_dir(&devices)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut seen = Vec::new();
    for name in names {
        let Some((device, _)) = name.split_once(':') else {
            continue;
        };
        let class = std::fs::read_to_string(devices.join(&name).join("bInterfaceClass"))
            .unwrap_or_default();
        if class.trim() != "01" || seen.iter().any(|d| d == device) {
            continue;
        }
        seen.push(device.to_string());
        let dir = devices.join(device);
        let control = std::fs::read_to_string(dir.join("power/control")).unwrap_or_default();
        if control.trim() != "auto" {
            continue;
        }
        let product = std::fs::read_to_string(dir.join("product"))
            .map(|p| clean(&p))
            .ok()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| device.to_string());
        notes.push(format!(
            "USB audio: {product} may autosuspend; reaper-suite --tune keeps USB audio interfaces awake"
        ));
    }
    notes
}

/// `hardware_notes` for this machine (`NIRUWM_SYSFS_ROOT` and
/// `NIRUWM_SYSTEM_ROOT` point them elsewhere in tests).
fn system_notes() -> Vec<String> {
    let root = |var: &str, default: &str| {
        std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(default))
    };
    hardware_notes(
        &root("NIRUWM_SYSFS_ROOT", "/sys"),
        &root("NIRUWM_SYSTEM_ROOT", "/"),
    )
}

/// `:0`, `:0.0` and `unix:0` are the same display for this purpose.
pub fn same_display(a: &str, b: &str) -> bool {
    fn norm(d: &str) -> String {
        let d = d.trim();
        let (host, rest) = d.rsplit_once(':').unwrap_or(("", d));
        let host = if host == "unix" { "" } else { host };
        let number = rest.split('.').next().unwrap_or(rest);
        format!("{host}:{number}")
    }
    !a.trim().is_empty() && norm(a) == norm(b)
}

fn proc_uid(dir: &Path) -> Option<u32> {
    let status = std::fs::read_to_string(dir.join("status")).ok()?;
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn proc_display(dir: &Path) -> Option<String> {
    let env = std::fs::read(dir.join("environ")).ok()?;
    env.split(|b| *b == 0).find_map(|entry| {
        entry
            .strip_prefix(b"DISPLAY=")
            .map(|v| String::from_utf8_lossy(v).to_string())
    })
}

/// picom processes of this user on this display, oldest first, with their
/// command lines. Another X session's compositor is never touched.
pub fn session_picoms(display: &str) -> Vec<(u32, Vec<String>)> {
    let uid = unsafe { libc::getuid() };
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let dir = entry.path();
        let comm = std::fs::read_to_string(dir.join("comm")).unwrap_or_default();
        if comm.trim() != "picom" || proc_uid(&dir) != Some(uid) {
            continue;
        }
        if !proc_display(&dir).is_some_and(|d| same_display(&d, display)) {
            continue;
        }
        let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        let argv: Vec<String> = cmdline
            .split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).to_string())
            .collect();
        if argv.is_empty() {
            continue;
        }
        found.push((pid, argv));
    }
    found.sort_by_key(|(pid, _)| *pid);
    found
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
        && std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| {
                s.rsplit_once(')')
                    .map(|(_, r)| r.trim_start().starts_with('Z'))
            })
            != Some(true)
}

/// Stop picom processes: TERM, then KILL after three seconds. A stopped
/// picom that is a child of this process is reaped, so a long-lived session
/// daemon never keeps a `[picom] <defunct>` around.
pub fn stop_picoms(pids: &[u32]) -> bool {
    for &pid in pids {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while pids.iter().any(|&p| alive(p)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    for &pid in pids {
        if alive(pid) {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    std::thread::sleep(Duration::from_millis(50));
    for &pid in pids {
        reap(pid);
    }
    !pids.iter().any(|&p| alive(p))
}

/// Collect the exit status of `pid` when it is a finished child of this
/// process; nothing otherwise (ECHILD for anyone else's process, 0 while it
/// runs). Only this one PID is waited for, never "any child", so a status
/// another thread waits for is never taken from it.
fn reap(pid: u32) {
    let mut status = 0;
    // SAFETY: waitpid with WNOHANG on one PID; no memory is shared.
    unsafe {
        libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG);
    }
}

/// Start picom again with the command line it had. The child is waited for
/// on a thread of its own that sleeps in waitpid (no wakeups): `picom -b`
/// forks and its parent exits at once, a plain picom runs until frugal or
/// studio mode stops it; either way no zombie stays behind.
pub fn start_picom(argv: &[String], display: &str) -> std::result::Result<(), String> {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", argv[0]))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    let reaper = std::thread::Builder::new()
        .name("picom-reaper".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            let _ = tx.send(child.wait());
        });
    if reaper.is_err() {
        // No thread: stop_picoms still reaps it by PID when it stops it.
        eprintln!("niruwm: compositor {pid}: no reaper thread");
    }
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(50));
        if let Ok(Ok(status)) = rx.try_recv() {
            // `picom -b` forks and the parent exits 0.
            if !status.success() {
                return Err(format!("picom exited: {status}"));
            }
        }
        if !session_picoms(display).is_empty() {
            return Ok(());
        }
    }
    if session_picoms(display).is_empty() {
        Err("picom did not start again".into())
    } else {
        Ok(())
    }
}

pub struct Session<'a> {
    pub c: &'a RustConnection,
    pub root: Window,
    pub display: String,
}

impl Session<'_> {
    /// The registry atoms, interned once per process.
    fn atoms(&self) -> Result<&'static nirux_ipc::Atoms> {
        nirux_ipc::Atoms::shared(self.c).map_err(|e| e.to_string().into())
    }

    pub fn get(&self, p: Prop) -> Result<Option<String>> {
        self.atoms()?
            .read_text(self.c, self.root, p)
            .map_err(|e| e.to_string().into())
    }

    pub fn set(&self, p: Prop, value: &str) -> Result<()> {
        self.atoms()?
            .write_text(self.c, self.root, p, value)
            .map_err(|e| e.to_string())?;
        self.sync()
    }

    pub fn delete(&self, p: Prop) -> Result<()> {
        self.atoms()?
            .delete(self.c, self.root, p)
            .map_err(|e| e.to_string())?;
        self.sync()
    }

    /// Wait until the server has applied every request: `flush` only hands
    /// them to the socket, and a reader that asks right after this process
    /// exits (the launcher, a script, a test) could still see the old value.
    fn sync(&self) -> Result<()> {
        self.c.get_input_focus()?.reply()?;
        Ok(())
    }

    /// `Some(true/false)` from `_NIRUWM_STUDIO`, `None` when the running
    /// window manager does not publish it (older than 0.20).
    pub fn switch(&self) -> Result<Option<bool>> {
        Ok(self.get(SWITCH)?.map(|t| t.trim() == "on"))
    }

    fn saved(&self) -> Result<Option<Saved>> {
        Ok(self.get(SAVED)?.and_then(|t| Saved::parse(&t)))
    }

    fn save(&self, saved: &Saved) -> Result<()> {
        self.set(SAVED, &saved.format())
    }
}

/// What studio mode needs from the rest of the suite; the real one runs
/// niructl's own helpers, tests can replace it.
pub trait Effects {
    fn dnd_is_on(&mut self) -> Option<bool>;
    fn dnd_apply(&mut self, on: bool) -> Result<()>;
    /// `(active, available)` power profiles, or why there are none.
    fn power(&mut self) -> std::result::Result<(String, Vec<String>), String>;
    fn set_power(&mut self, profile: &str) -> Result<()>;
    /// The profile to put back when studio mode ends, given the one it
    /// found. With `[battery] auto_profile` that is the profile of the power
    /// source now (it may have been unplugged meanwhile), unless a profile
    /// chosen by hand holds.
    fn restore_profile(&mut self, before: &str) -> String {
        before.to_string()
    }
    /// "ac", "battery" or "unknown" (no system battery; counts as AC).
    fn power_source(&mut self) -> String {
        "unknown".into()
    }
    /// Show a notification (studio mode's own: the charger request). The
    /// default shows nothing.
    fn notify(&mut self, _summary: &str, _body: &str) {}
    /// PipeWire's `settings` metadata (`pw-metadata -n settings`).
    fn pw_settings(&mut self) -> std::result::Result<Vec<(String, String)>, String> {
        Err("pw-metadata is not available".into())
    }
    /// Set one key of PipeWire's `settings` metadata.
    fn pw_set(&mut self, _key: &str, _value: &str) -> Result<()> {
        Err("pw-metadata is not available".into())
    }
}

/// What the forced PipeWire values are called in the lines.
fn pw_label(key: &str) -> &'static str {
    if key == FORCE_RATE {
        "PipeWire rate"
    } else {
        "PipeWire buffer"
    }
}

fn pw_describe(key: &str, value: &str) -> String {
    match (key, value) {
        (_, "0") => "PipeWire's own".into(),
        (FORCE_RATE, v) => format!("{v} Hz"),
        (_, v) => format!("{v} frames"),
    }
}

/// Force the configured PipeWire quantum and rate, recording what was there.
pub fn pw_force(cfg: &StudioConfig, fx: &mut dyn Effects, saved: &mut Saved) {
    let wanted: Vec<(&str, u32)> = [
        (FORCE_QUANTUM, cfg.pipewire_quantum),
        (FORCE_RATE, cfg.pipewire_rate),
    ]
    .into_iter()
    .filter(|(_, v)| *v != 0)
    .collect();
    if wanted.is_empty() {
        return;
    }
    let pairs = match fx.pw_settings() {
        Ok(pairs) => pairs,
        Err(e) => {
            saved.notes.push(format!("PipeWire: {e}"));
            return;
        }
    };
    for (key, value) in wanted {
        let label = pw_label(key);
        let value = value.to_string();
        let mut before = pw_value(&pairs, key);
        if key == FORCE_QUANTUM && before != "0" && pw_value(&pairs, MARK_QUANTUM) == before {
            // 0.59 buffer: forced by an earlier studio session.
            saved.notes.push(format!(
                "{label} {} was left from an earlier studio session; PipeWire's own comes back at the end",
                pw_describe(key, &before)
            ));
            before = "0".into();
        }
        if before == value {
            saved.notes.push(format!(
                "{label} was already forced to {}",
                pw_describe(key, &value)
            ));
            continue;
        }
        match fx.pw_set(key, &value) {
            Ok(()) => {
                if key == FORCE_QUANTUM {
                    let _ = fx.pw_set(MARK_QUANTUM, &value);
                    saved.buffer_by = "studio".into();
                    saved.buffer_kind = "record".into();
                }
                let pair = Some((before, value));
                if key == FORCE_RATE {
                    saved.rate = pair;
                } else {
                    saved.quantum = pair;
                }
            }
            Err(e) => saved.notes.push(format!("{label}: {e}")),
        }
    }
}

/// Put back one forced PipeWire value, unless it changed meanwhile.
pub fn pw_restore(fx: &mut dyn Effects, key: &str, before: &str, set: &str) -> String {
    let label = pw_label(key);
    match fx.pw_settings() {
        Ok(pairs) => {
            let now = pw_value(&pairs, key);
            if now != set {
                format!(
                    "{label}: changed to {} meanwhile; left as it is",
                    pw_describe(key, &now)
                )
            } else {
                match fx.pw_set(key, before) {
                    Ok(()) => {
                        if key == FORCE_QUANTUM {
                            let _ = fx.pw_set(MARK_QUANTUM, "0");
                        }
                        format!("{label}: {} again", pw_describe(key, before))
                    }
                    Err(e) => format!("{label}: {e}"),
                }
            }
        }
        Err(e) => format!("{label}: {e}"),
    }
}

/// 0.58.1: PipeWire started again while studio mode is on (a restart of
/// the user service, a crash): its settings metadata starts empty, so the
/// forced buffer and rate are gone while studio mode still says "on".
/// Force them again. A value that is neither PipeWire's own ("0") nor
/// ours was set by someone else meanwhile and is left alone. Returns a
/// line per value it forced again or left. Err when PipeWire does not
/// answer yet (the caller tries again).
pub fn pw_reforce(saved: &Saved, fx: &mut dyn Effects) -> std::result::Result<Vec<String>, String> {
    let wanted: Vec<(&str, &str)> = [
        (FORCE_QUANTUM, saved.quantum.as_ref()),
        (FORCE_RATE, saved.held_rate.as_ref().or(saved.rate.as_ref())),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.map(|(_, set)| (k, set.as_str())))
    .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let pairs = fx.pw_settings()?;
    let mut lines = Vec::new();
    for (key, set) in wanted {
        let label = pw_label(key);
        let now = pw_value(&pairs, key);
        if now == set {
            continue;
        }
        if now != "0" {
            lines.push(format!(
                "{label}: changed to {} meanwhile; left as it is",
                pw_describe(key, &now)
            ));
            continue;
        }
        match fx.pw_set(key, set) {
            Ok(()) => {
                if key == FORCE_QUANTUM {
                    let _ = fx.pw_set(MARK_QUANTUM, set);
                }
                lines.push(format!(
                    "{label}: {} again (PipeWire started again)",
                    pw_describe(key, set)
                ))
            }
            Err(e) => return Err(format!("{label}: {e}")),
        }
    }
    Ok(lines)
}

/// 0.59.1: the program holding the buffer is gone (killed or crashed
/// before it let go): studio mode gets its own size back, as if it had
/// let go. The session daemon looks every few seconds. Returns the line
/// for the log when it did.
pub fn holder_left(
    s: &Session,
    cfg: &StudioConfig,
    fx: &mut dyn Effects,
) -> std::result::Result<Option<String>, String> {
    if s.switch().map_err(|e| e.to_string())? != Some(true) {
        return Ok(None);
    }
    let Some(saved) = s.saved().map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if !holder_gone(&saved, alive) {
        return Ok(None);
    }
    let who = format!("{} (process {})", saved.buffer_by, saved.buffer_pid);
    let ask = BufferAsk {
        what: BufferWhat::Release,
        by: Some(saved.buffer_by.clone()),
        recording: false,
        force: false,
        pid: None,
        rate: None,
    };
    let lines = buffer(s, cfg, fx, &ask).map_err(|e| e.to_string())?;
    Ok(Some(format!(
        "{who} is gone; {}",
        lines.first().cloned().unwrap_or_default()
    )))
}

/// `pw_reforce` for this session, when studio mode is on (the session
/// daemon calls it when PipeWire's process changed).
pub fn pipewire_restarted(
    s: &Session,
    fx: &mut dyn Effects,
) -> std::result::Result<Vec<String>, String> {
    let _guard = lock(&s.display);
    if s.switch().map_err(|e| e.to_string())? != Some(true) {
        return Ok(Vec::new());
    }
    let Some(saved) = s.saved().map_err(|e| e.to_string())? else {
        return Ok(Vec::new());
    };
    pw_reforce(&saved, fx)
}

/// The process id of this user's PipeWire daemon (`pipewire`, not
/// `pipewire-pulse` or a filter-chain one: the one with no arguments or
/// only its own config), under `proc` (/proc; a folder in tests).
pub fn pipewire_pid(proc: &Path, uid: u32) -> Option<u32> {
    let mut best: Option<u32> = None;
    for e in std::fs::read_dir(proc).ok()?.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let dir = e.path();
        if std::fs::read_to_string(dir.join("comm"))
            .ok()
            .as_deref()
            .map(str::trim)
            != Some("pipewire")
        {
            continue;
        }
        if proc_uid(&dir) != Some(uid) {
            continue;
        }
        // The main daemon: `pipewire` alone (filter chains run
        // `pipewire -c filter-chain.conf`).
        let argv = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        if argv.split(|b| *b == 0).filter(|a| !a.is_empty()).count() > 1 {
            continue;
        }
        best = Some(best.map_or(pid, |b| b.min(pid)));
    }
    best
}

/// The profile studio mode selects for a power source, and a note when it
/// leaves the profile alone on battery although one is set for AC.
pub fn power_target<'a>(cfg: &'a StudioConfig, source: &str) -> (Option<&'a str>, Option<String>) {
    let target = cfg.power_profile_for(source);
    let note = (target.is_none() && source == "battery" && cfg.power_profile().is_some())
        .then(|| BATTERY_NOTE.into());
    (target, note)
}

const BATTERY_NOTE: &str =
    "power profile: left alone on battery ([studio] power_profile_battery); performance once the charger is plugged in";

/// The notification that asks for the charger (`[studio] battery_notice`).
pub const CHARGER_SUMMARY: &str = "Studio mode: plug in the charger";

pub fn charger_body(target: &str) -> String {
    format!(
        "On battery the power profile is left as it is. Plug in the charger and it switches to {target} for recording."
    )
}

/// Select `target`, recording what was there in `saved`. A note when it was
/// already active, is not offered or fails.
fn select_power(target: &str, fx: &mut dyn Effects, saved: &mut Saved) {
    match fx.power() {
        Ok((active, _)) if active == target => {
            saved
                .notes
                .push(format!("power profile was already {target}"));
        }
        Ok((active, profiles)) if profiles.iter().any(|p| p == target) => {
            match fx.set_power(target) {
                Ok(()) => saved.power = Some((active, target.to_string())),
                Err(e) => saved.notes.push(format!("power profile: {e}")),
            }
        }
        Ok(_) => saved
            .notes
            .push(format!("power profile {target} is not offered here")),
        Err(e) => saved.notes.push(format!("power profile: {e}")),
    }
}

/// The charger was plugged in (or the source is AC again) while studio mode
/// is on: select the AC profile studio mode left alone on battery. Returns a
/// line for a notification when it changed the profile. Called by the
/// session daemon on power-source changes; a no-op unless studio mode is on
/// and waits for AC.
pub fn plugged_in(s: &Session, cfg: &StudioConfig, fx: &mut dyn Effects) -> Result<Option<String>> {
    let _guard = lock(&s.display);
    if s.switch()? != Some(true) {
        return Ok(None);
    }
    let Some(mut saved) = s.saved()? else {
        return Ok(None);
    };
    if !saved.power_wait || fx.power_source() == "battery" {
        return Ok(None);
    }
    saved.power_wait = false;
    saved.notes.retain(|n| n != BATTERY_NOTE);
    let Some(target) = cfg.power_profile_for("ac") else {
        s.save(&saved)?;
        return Ok(None);
    };
    select_power(target, fx, &mut saved);
    s.save(&saved)?;
    Ok(saved
        .power
        .as_ref()
        .map(|(before, now)| format!("power profile {now} (was {before})")))
}

// ── Xruns ────────────────────────────────────────────────────────────────
//
// While studio mode is on, the session daemon runs one `pw-top -b` and feeds
// its lines here. pw-top prints the graph once a second: a header line, then
// one row per node with its ERR count (xruns and late wakeups). Only driver
// rows count (a follower's row repeats its driver's trouble, and starts with
// `+` before the name); a count is compared with the same driver's previous
// row, so it does not matter whether pw-top counts from its own start or from
// the node's.

/// One driver row of `pw-top -b`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverRow {
    pub id: u32,
    pub quantum: u32,
    pub rate: u32,
    pub errors: u64,
    pub name: String,
}

/// A driver row of `pw-top -b` (`S ID QUANT RATE WAIT BUSY W/Q B/Q ERR
/// FORMAT NAME`); None for the header, followers and anything else.
pub fn parse_pw_top_row(line: &str) -> Option<DriverRow> {
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.len() < 9 || words[0].chars().count() != 1 {
        return None;
    }
    let id = words[1].parse().ok()?;
    let quantum = words[2].parse().ok()?;
    let rate = words[3].parse().ok()?;
    let errors = words[8].parse().ok()?;
    let rest = &words[9..];
    if rest.contains(&"+") {
        return None;
    }
    // The name follows the format (sample format, channels, rate), which
    // an idle driver leaves out.
    let name = match rest {
        [format, channels, hz, name @ ..]
            if channels.parse::<u32>().is_ok()
                && hz.parse::<u32>().is_ok()
                && !format.is_empty() =>
        {
            name.join(" ")
        }
        _ => rest.join(" "),
    };
    Some(DriverRow {
        id,
        quantum,
        rate,
        errors,
        name,
    })
}

/// Whether a `pw-top -b` line starts a new refresh (its header).
pub fn is_pw_top_header(line: &str) -> bool {
    let mut words = line.split_whitespace();
    words.next() == Some("S") && words.next() == Some("ID") && line.contains("ERR")
}

/// What to say when xruns repeat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XrunNotice {
    pub summary: String,
    pub body: String,
}

/// The root property with the xrun warning for NIRUBAR's `xruns` module:
/// the summary on the first line, the advice after it. Absent while there
/// is nothing to show. Not in the nirux-ipc registry (yet).
pub const XRUNS_PROP: &str = "_NIRUWM_XRUNS";

impl XrunNotice {
    /// The text of [`XRUNS_PROP`].
    pub fn text(&self) -> String {
        format!("{}\n{}", self.summary, self.body)
    }
}

/// Counts xruns from `pw-top -b` lines and decides when to say so: more
/// than `[studio] xrun_limit` within `xrun_window_seconds`. While that
/// holds, every refresh with new xruns says it again with the new count
/// (the bar's indicator is updated, never stacked). Xruns in the grace
/// time (`xrun_grace_seconds`) after the first refresh, and after a driver
/// appears or changes its quantum or rate, are left out: switching the
/// quantum (studio mode turning on, a DAW opening its device) drops a few
/// blocks by itself.
#[derive(Debug, Default)]
pub struct XrunCounter {
    /// The rows of the refresh being read.
    rows: Vec<DriverRow>,
    /// Each driver's count at the last refresh.
    last: std::collections::HashMap<u32, u64>,
    /// New xruns per refresh: when, how many, on which driver.
    events: std::collections::VecDeque<(Instant, u64, DriverRow)>,
    /// All xruns seen since studio mode turned on, for `session status`.
    pub total: u64,
    /// The first refresh (the grace time after it).
    started: Option<Instant>,
    /// Each driver's (quantum, rate) at the last refresh.
    clock: std::collections::HashMap<u32, (u32, u32)>,
    /// Drivers in their own grace time, until when.
    settling: std::collections::HashMap<u32, Instant>,
    /// Xruns left out in grace times, for `session status`.
    pub settled: u64,
}

impl XrunCounter {
    /// One line of `pw-top -b`. When a notice is due: how many xruns, and
    /// the driver that had the most (see [`xrun_notice`]).
    pub fn line(
        &mut self,
        line: &str,
        now: Instant,
        cfg: &StudioConfig,
    ) -> Option<(u64, DriverRow)> {
        if is_pw_top_header(line) {
            return self.refresh(now, cfg);
        }
        if let Some(row) = parse_pw_top_row(line) {
            self.rows.push(row);
        }
        None
    }

    /// The end of one refresh (the next header): count what is new.
    fn refresh(&mut self, now: Instant, cfg: &StudioConfig) -> Option<(u64, DriverRow)> {
        let rows = std::mem::take(&mut self.rows);
        let mut seen = std::collections::HashMap::new();
        let mut fresh = false;
        let grace = Duration::from_secs(u64::from(cfg.xrun_grace_seconds));
        let started = *self.started.get_or_insert(now);
        // No driver known yet: this refresh is the baseline.
        let baseline = self.clock.is_empty();
        let mut clock = std::collections::HashMap::new();
        for row in rows {
            // The first sight of a driver is its baseline.
            let new = self
                .last
                .get(&row.id)
                .map(|before| row.errors.saturating_sub(*before))
                .unwrap_or(0);
            seen.insert(row.id, row.errors);
            // A driver that appears after the first refresh, or whose
            // quantum or rate changed, settles first.
            let now_clock = (row.quantum, row.rate);
            match self.clock.get(&row.id) {
                Some(c) if *c != now_clock => {
                    self.settling.insert(row.id, now + grace);
                }
                None if !baseline => {
                    self.settling.insert(row.id, now + grace);
                }
                _ => {}
            }
            clock.insert(row.id, now_clock);
            let settling = now < started + grace
                || self.settling.get(&row.id).is_some_and(|until| now < *until);
            if new > 0 && settling {
                self.settled += new;
                continue;
            }
            if new > 0 {
                fresh = true;
                self.total += new;
                self.events.push_back((now, new, row));
            }
        }
        // A driver that went away starts again from its next count.
        self.last = seen;
        self.clock = clock;
        self.settling.retain(|_, until| now < *until);
        let window = Duration::from_secs(u64::from(cfg.xrun_window_seconds));
        while self
            .events
            .front()
            .is_some_and(|(at, _, _)| now.duration_since(*at) > window)
        {
            self.events.pop_front();
        }
        let count: u64 = self.events.iter().map(|(_, n, _)| n).sum();
        if !fresh || count <= u64::from(cfg.xrun_limit) {
            return None;
        }
        // The driver with the most of them is the one to advise about.
        let mut by_driver: Vec<(u64, &DriverRow)> = Vec::new();
        for (_, n, row) in &self.events {
            match by_driver.iter_mut().find(|(_, r)| r.id == row.id) {
                Some((sum, _)) => *sum += n,
                None => by_driver.push((*n, row)),
            }
        }
        by_driver.sort_by_key(|a| std::cmp::Reverse(a.0));
        let row = by_driver.first().map(|(_, row)| (*row).clone())?;
        Some((count, row))
    }

    /// The warning was dismissed: only xruns from now on count towards the
    /// next one.
    pub fn forget(&mut self) {
        self.events.clear();
    }
}

/// The notice for `count` xruns, mostly on `row`'s driver; `profile` is the
/// power profile now.
pub fn xrun_notice(
    count: u64,
    cfg: &StudioConfig,
    row: &DriverRow,
    profile: Option<&str>,
) -> XrunNotice {
    XrunNotice {
        summary: format!(
            "Audio dropouts: {count} xruns in {} s",
            cfg.xrun_window_seconds
        ),
        body: xrun_advice(row, profile),
    }
}

/// Buffer advice for xruns on `row`'s driver.
pub fn xrun_advice(row: &DriverRow, profile: Option<&str>) -> String {
    let mut lines = Vec::new();
    let device = if row.name.is_empty() {
        "The audio device".to_string()
    } else {
        row.name.clone()
    };
    if row.quantum > 0 && row.rate > 0 {
        let ms = f64::from(row.quantum) * 1000.0 / f64::from(row.rate);
        lines.push(format!(
            "{device} runs a buffer of {} frames at {} Hz ({ms:.1} ms).",
            row.quantum, row.rate
        ));
    }
    if row.quantum >= 2048 {
        lines.push(
            "The buffer is already large: look for a busy CPU, or a USB hub between the audio interface and the computer."
                .into(),
        );
    } else {
        let next = if row.quantum == 0 {
            512
        } else {
            (row.quantum * 2).min(8192)
        };
        lines.push(format!(
            "Try a larger buffer, {next} frames, for playing and mixing: the DAW's own buffer (NIRUDAW: PLAY BUFFER in Settings > Audio, or RAISE BUFFER in the CPU popover), niructl studio buffer {next}, or [studio] pipewire_quantum_play = {next} (Settings, Studio mode). A larger buffer adds latency; record at the smaller one."
        ));
    }
    if let Some(profile) = profile.filter(|p| *p != "performance") {
        lines.push(format!(
            "The power profile is {profile}; performance helps (on battery, plug in the charger)."
        ));
    }
    lines.join("\n")
}

/// Serialise studio commands of this display (a key pressed twice, a DAW
/// window opening while the launcher toggles).
pub fn lock(display: &str) -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let name: String = display
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = dir.join(format!("niruwm-studio-{name}.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Some(file);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub struct Options {
    pub auto: bool,
    pub session_end: bool,
}

/// Turn studio mode on. Returns the lines to print.
pub fn on(
    s: &Session,
    cfg: &StudioConfig,
    fx: &mut dyn Effects,
    opt: &Options,
) -> Result<Vec<String>> {
    let _guard = lock(&s.display);
    if s.switch()?.is_none() {
        return Err(
            "the running window manager has no studio mode; log out/in to activate NIRUWM 0.20"
                .into(),
        );
    }
    if opt.auto && !cfg.auto_enable {
        return Ok(vec![
            "studio auto-enable is off ([studio] auto_enable)".into()
        ]);
    }
    if s.switch()? == Some(true) {
        if let Some(mut saved) = s.saved()? {
            // Asked for by hand: it now stays on when the DAW closes.
            if saved.auto && !opt.auto {
                saved.auto = false;
                s.save(&saved)?;
            }
        }
        return Ok(vec!["studio on".into()]);
    }
    let mut saved = Saved {
        auto: opt.auto,
        ..Saved::default()
    };
    let mut lines = Vec::new();
    // Each step is recorded at once, so an interrupted command can still be
    // undone by `studio off`.
    if cfg.idle {
        s.set(IDLE_INHIBIT, HOLDER)?;
        saved.idle = true;
        s.save(&saved)?;
        if s.get(IDLE_FEATURES)?.is_none() {
            saved.notes.push(
                "NIRUIDLE 0.20 is not running in this session; the idle lock may still start until you log out and in".into(),
            );
        }
    }
    // The power profile before DND, so the charger request still shows.
    let (target, note) = power_target(cfg, &fx.power_source());
    if note.is_some() {
        // On battery with an AC profile set: switch once plugged in.
        saved.power_wait = true;
        if cfg.battery_notice {
            if let Some(ac) = cfg.power_profile() {
                fx.notify(CHARGER_SUMMARY, &charger_body(ac));
            }
        }
    }
    saved.notes.extend(note);
    if let Some(target) = target {
        select_power(target, fx, &mut saved);
    }
    s.save(&saved)?;
    if cfg.dnd {
        match fx.dnd_is_on() {
            Some(false) => match fx.dnd_apply(true) {
                Ok(()) => saved.dnd = true,
                Err(e) => saved.notes.push(format!("DND: {e}")),
            },
            Some(true) => saved.notes.push("DND was already on; left on".into()),
            None => saved
                .notes
                .push("DND: no notification daemon answered".into()),
        }
        s.save(&saved)?;
    }
    if cfg.pipewire_quantum != 0 || cfg.pipewire_rate != 0 {
        pw_force(cfg, fx, &mut saved);
        s.save(&saved)?;
    }
    if cfg.compositor {
        let running = session_picoms(&s.display);
        if let Some((_, argv)) = running.first() {
            saved.picom = Some(argv.clone());
            s.save(&saved)?;
            let pids: Vec<u32> = running.iter().map(|(p, _)| *p).collect();
            if !stop_picoms(&pids) {
                saved.notes.push("picom did not stop".into());
            }
        } else {
            saved.notes.push("compositor was not running".into());
        }
        s.save(&saved)?;
    }
    if cfg.shield {
        // 0.60: desktop programs step aside (the session daemon keeps
        // lowering the ones started later).
        let env = crate::shield::Env::system(&s.display);
        let _g = crate::shield::lock(&env);
        let pol = crate::shield::Policy::new(&env, &cfg.shield_cpus, &cfg.shield_exempt);
        crate::shield::sweep(
            &env,
            &pol,
            &mut crate::shield::Real,
            &mut Default::default(),
        );
    }
    // 0.60: the CPU at full speed (not on battery: the battery profile
    // is kept there).
    let cpu = if cfg.cpu_performance && fx.power_source() != "battery" {
        crate::cpuperf::apply(&crate::cpuperf::Env::system(&s.display))
    } else {
        Vec::new()
    };
    s.set(SWITCH, "on")?;
    lines.push("studio on".into());
    lines.extend(describe(&saved));
    if !saved.idle {
        lines.push(idle_line(cfg).into());
    }
    lines.extend(shield_lines(&s.display));
    lines.extend(cpu);
    lines.extend(system_notes().into_iter().map(|n| format!("note: {n}")));
    Ok(lines)
}

/// Turn studio mode off and put back what it changed.
pub fn off(s: &Session, fx: &mut dyn Effects, opt: &Options) -> Result<Vec<String>> {
    let _guard = lock(&s.display);
    let switch = s.switch()?;
    let saved = s.saved()?;
    if opt.auto && !saved.as_ref().is_some_and(|saved| saved.auto) {
        // Turned on by hand: closing the DAW leaves it on.
        return Ok(vec![format!(
            "studio {}",
            if switch == Some(true) { "on" } else { "off" }
        )]);
    }
    let Some(saved) = saved else {
        let _ = shield_restore(&s.display);
        let _ = cpu_restore(&s.display);
        if switch == Some(true) {
            s.set(SWITCH, "off")?;
        }
        if s.get(IDLE_INHIBIT)?.as_deref() == Some(HOLDER) {
            s.delete(IDLE_INHIBIT)?;
        }
        return Ok(vec!["studio off".into()]);
    };
    let mut lines = vec!["studio off".to_string()];
    // In reverse order of `on`: the CPU and the shield first (0.60).
    lines.extend(cpu_restore(&s.display));
    lines.extend(shield_restore(&s.display));
    if let Some(argv) = &saved.picom {
        if opt.session_end {
            // The session stops the compositor itself on logout.
        } else if !session_picoms(&s.display).is_empty() {
            lines.push("compositor: already running again; left as it is".into());
        } else {
            match start_picom(argv, &s.display) {
                Ok(()) => lines.push("compositor: started again".into()),
                Err(e) => lines.push(format!("compositor: {e}")),
            }
        }
    }
    // PipeWire can outlive the X session (a systemd user service), so the
    // session end puts the forced values back too. A program's project
    // rate first (0.60), then studio mode's own.
    if let Some((before, set)) = &saved.held_rate {
        lines.push(pw_restore(fx, FORCE_RATE, before, set));
    }
    if let Some((before, set)) = &saved.rate {
        lines.push(pw_restore(fx, FORCE_RATE, before, set));
    }
    if let Some((before, set)) = &saved.quantum {
        lines.push(pw_restore(fx, FORCE_QUANTUM, before, set));
    }
    if let Some((before, set)) = &saved.power {
        let back = fx.restore_profile(before);
        match fx.power() {
            Ok((active, _)) if active == *set && back == *set => {
                lines.push(format!("power profile: {back} (follows the power source)"))
            }
            Ok((active, _)) if active == *set => match fx.set_power(&back) {
                Ok(()) if back == *before => lines.push(format!("power profile: {before} again")),
                Ok(()) => lines.push(format!("power profile: {back} (follows the power source)")),
                Err(e) => lines.push(format!("power profile: {e}")),
            },
            Ok((active, _)) => lines.push(format!(
                "power profile: changed to {active} meanwhile; left as it is"
            )),
            Err(e) => lines.push(format!("power profile: {e}")),
        }
    }
    if saved.dnd {
        match fx.dnd_is_on() {
            Some(true) => match fx.dnd_apply(false) {
                Ok(()) => lines.push("DND: off again".into()),
                Err(e) => lines.push(format!("DND: {e}")),
            },
            Some(false) => lines.push("DND: already off".into()),
            None => lines.push("DND: no notification daemon answered".into()),
        }
    }
    if saved.idle && s.get(IDLE_INHIBIT)?.as_deref() == Some(HOLDER) {
        s.delete(IDLE_INHIBIT)?;
        lines.push("idle: screen saver and lock active again".into());
    }
    s.delete(SAVED)?;
    s.set(SWITCH, "off")?;
    Ok(lines)
}

/// 0.60: the shield's lines for `on` and `status` (none when it is off).
fn shield_lines(display: &str) -> Vec<String> {
    let env = crate::shield::Env::system(display);
    if !env.state.exists() {
        return Vec::new();
    }
    crate::shield::describe(&env)
}

/// 0.60: put back what the shield changed (nothing when it is off).
pub fn shield_restore(display: &str) -> Vec<String> {
    let env = crate::shield::Env::system(display);
    let _g = crate::shield::lock(&env);
    crate::shield::restore(&env, &mut crate::shield::Real)
}

/// 0.60: put back the CPU's energy preference or governor (nothing when
/// studio mode changed none).
pub fn cpu_restore(display: &str) -> Vec<String> {
    crate::cpuperf::restore(&crate::cpuperf::Env::system(display))
}

/// 0.60: the CPU at full speed now (`[studio] cpu_performance` changed
/// while studio mode is on, the charger plugged in).
pub fn cpu_apply(display: &str) -> Vec<String> {
    crate::cpuperf::apply(&crate::cpuperf::Env::system(display))
}

/// 0.61: what the idle ladder does while studio mode is on with `[studio]
/// idle = false` (with `idle = true` it is paused whole).
pub fn idle_line(cfg: &StudioConfig) -> &'static str {
    if cfg.screensaver {
        "idle: screen saver, lock and display-off as usual ([studio] idle = false, screensaver = true)"
    } else {
        "idle: lock and display-off as usual; a plain blank instead of the screen saver"
    }
}

/// Human lines about what studio mode holds.
pub fn describe(saved: &Saved) -> Vec<String> {
    let mut lines = Vec::new();
    if saved.idle {
        lines.push("idle: screen saver, lock and display-off paused".into());
    }
    if saved.dnd {
        lines.push("DND: on (was off)".into());
    }
    if let Some((before, now)) = &saved.power {
        lines.push(format!("power profile: {now} (was {before})"));
    }
    if let Some((before, now)) = &saved.quantum {
        lines.push(format!(
            "PipeWire buffer: {} (was {})",
            pw_describe(FORCE_QUANTUM, now),
            pw_describe(FORCE_QUANTUM, before)
        ));
    }
    if saved.quantum.is_some() && !saved.buffer_by.is_empty() {
        lines.push(buffer_holder_line(saved));
    }
    if let Some((before, now)) = &saved.held_rate {
        lines.push(format!(
            "PipeWire rate: {} {} (was {})",
            pw_describe(FORCE_RATE, now),
            rate_whose(&saved.held_rate_by),
            pw_describe(FORCE_RATE, before)
        ));
    }
    if let Some((before, now)) = &saved.rate {
        lines.push(format!(
            "PipeWire rate: {} (was {})",
            pw_describe(FORCE_RATE, now),
            pw_describe(FORCE_RATE, before)
        ));
    }
    if let Some(argv) = &saved.picom {
        lines.push(format!("compositor: stopped ({})", argv.join(" ")));
    }
    if saved.auto {
        lines.push("turned on by a DAW window; off when the last one closes".into());
    }
    for note in &saved.notes {
        lines.push(format!("note: {note}"));
    }
    lines
}

pub fn status(s: &Session) -> Result<Vec<String>> {
    match s.switch()? {
        None => Err(
            "the running window manager has no studio mode; log out/in to activate NIRUWM 0.20"
                .into(),
        ),
        Some(false) => Ok(vec!["studio off".into()]),
        Some(true) => {
            let mut lines = vec!["studio on".to_string()];
            if let Some(saved) = s.saved()? {
                lines.extend(describe(&saved));
            }
            lines.extend(shield_lines(&s.display));
            lines.extend(crate::cpuperf::describe(&crate::cpuperf::Env::system(
                &s.display,
            )));
            lines.extend(system_notes().into_iter().map(|n| format!("note: {n}")));
            Ok(lines)
        }
    }
}

/// `niructl studio …`
pub fn command(
    c: &RustConnection,
    root: Window,
    args: &[String],
    fx: &mut dyn Effects,
) -> Result<()> {
    const HELP: &str = "Usage: niructl studio on|off|toggle|status|reapply [--auto] [--quiet]\n       niructl studio buffer [record|play|toggle|FRAMES|release] [--by NAME] [--recording] [--force] [--rate HZ]\n       niructl studio shield [status|apply|restore]";
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let s = Session { c, root, display };
    let flag = |f: &str| args.iter().any(|a| a == f);
    let opt = Options {
        auto: flag("--auto"),
        session_end: flag("--session-end"),
    };
    let quiet = flag("--quiet");
    let action = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(String::as_str)
        .unwrap_or("status");
    let cfg = || Config::load().map(|c| c.studio).unwrap_or_default();
    let lines = match action {
        "buffer" => {
            let words: Vec<&str> = args
                .iter()
                .skip_while(|a| a.as_str() != "buffer")
                .skip(1)
                .map(String::as_str)
                .collect();
            let mut ask = BufferAsk::parse(&words).map_err(|e| format!("{e}\n{HELP}"))?;
            if ask.by.is_some() {
                ask.pid = std::env::var(BUFFER_PID_ENV)
                    .ok()
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .filter(|p| *p > 0);
                if ask.rate.is_none() {
                    ask.rate = buffer_rate(std::env::var(BUFFER_RATE_ENV).ok().as_deref());
                }
            }
            buffer(&s, &cfg(), fx, &ask)?
        }
        "status" => status(&s)?,
        // After a restart of PipeWire by hand (`fixaudio`): force studio
        // mode's buffer and rate again now instead of at the session
        // daemon's next look.
        "reapply" => {
            if s.switch()? != Some(true) {
                vec!["studio off; nothing to apply".into()]
            } else {
                let lines = pipewire_restarted(&s, fx)?;
                if lines.is_empty() {
                    vec!["studio on; nothing forced to apply again".into()]
                } else {
                    lines
                }
            }
        }
        "on" => on(&s, &cfg(), fx, &opt)?,
        "off" => off(&s, fx, &opt)?,
        "toggle" => {
            if s.switch()? == Some(true) {
                off(&s, fx, &opt)?
            } else {
                on(&s, &cfg(), fx, &opt)?
            }
        }
        _ => return Err(HELP.into()),
    };
    if quiet {
        if let Some(first) = lines.first() {
            println!("{first}");
        }
    } else {
        for line in lines {
            println!("{line}");
        }
    }
    Ok(())
}

// ------------------------------------------------------------ 0.59 buffer

/// What `niructl studio buffer` is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BufferWhat {
    Show,
    Record,
    Play,
    Toggle,
    Frames(u32),
    Release,
}

/// `niructl studio buffer WHAT [--by NAME] [--recording] [--force]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferAsk {
    pub what: BufferWhat,
    /// The program asking (None: by hand, which always wins).
    pub by: Option<String>,
    /// The program holds the buffer for a recording.
    pub recording: bool,
    /// Take it even from another program's recording.
    pub force: bool,
    /// 0.59.1: the asking program's process (`NIRUX_BUFFER_PID`, set by
    /// NIRUDAW 1.16.2 and later): its hold ends when it is gone.
    pub pid: Option<u32>,
    /// 0.60 rate: the asking program's project rate (`NIRUX_BUFFER_RATE`,
    /// set by NIRUDAW 1.17): PipeWire's rate is forced to it while the
    /// program holds the buffer.
    pub rate: Option<u32>,
}

/// The environment variable a program sets on `niructl studio buffer`
/// to name its project's sample rate.
pub const BUFFER_RATE_ENV: &str = "NIRUX_BUFFER_RATE";

/// A sample rate from `NIRUX_BUFFER_RATE` (None: not set, 0 or not a rate).
pub fn buffer_rate(text: Option<&str>) -> Option<u32> {
    text?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|r| (8_000..=768_000).contains(r))
}

/// The environment variable a program sets on `niructl studio buffer`
/// to name its own process (the holder).
pub const BUFFER_PID_ENV: &str = "NIRUX_BUFFER_PID";

/// Whether the holder in `saved` is gone (a process id that no longer
/// runs, by `alive`). A hold without a process id never ends by itself.
pub fn holder_gone(saved: &Saved, alive: impl Fn(u32) -> bool) -> bool {
    saved.buffer_pid != 0
        && !matches!(saved.buffer_by.as_str(), "" | "studio" | "you")
        && !alive(saved.buffer_pid)
}

impl BufferAsk {
    pub fn parse(words: &[&str]) -> std::result::Result<Self, String> {
        let mut ask = BufferAsk {
            what: BufferWhat::Show,
            by: None,
            recording: false,
            force: false,
            pid: None,
            rate: None,
        };
        let mut it = words.iter();
        while let Some(w) = it.next() {
            match *w {
                "--by" => {
                    let name = it.next().ok_or("--by needs a name")?;
                    let name = clean(name).to_lowercase();
                    if name.is_empty() || name == "you" || name == "studio" {
                        return Err(format!("--by {name}: not a program name"));
                    }
                    ask.by = Some(name);
                }
                "--recording" => ask.recording = true,
                "--force" => ask.force = true,
                // 0.60 rate: PipeWire's rate while this hold lasts (REAPER
                // by hand, reaper-suite; NIRUDAW names it in the env).
                "--rate" => {
                    let r = it.next().ok_or("--rate needs a sample rate")?;
                    ask.rate =
                        Some(buffer_rate(Some(r)).ok_or(format!("--rate {r}: not a sample rate"))?);
                }
                "--quiet" => {}
                "show" | "status" => ask.what = BufferWhat::Show,
                "record" | "rec" => ask.what = BufferWhat::Record,
                "play" | "mix" => ask.what = BufferWhat::Play,
                "toggle" => ask.what = BufferWhat::Toggle,
                "release" | "default" => ask.what = BufferWhat::Release,
                n => {
                    let f: u32 = n.parse().map_err(|_| format!("not a buffer size: {n}"))?;
                    if !f.is_power_of_two() || !(16..=8192).contains(&f) {
                        return Err(format!(
                            "a buffer is a power of two from 16 to 8192 frames, not {f}"
                        ));
                    }
                    ask.what = BufferWhat::Frames(f);
                }
            }
        }
        Ok(ask)
    }
}

/// "128 frames (2.7 ms at 48 kHz)".
pub fn frames_words(frames: &str, rate: u32) -> String {
    match frames.parse::<u32>() {
        Ok(0) | Err(_) => "PipeWire's own".into(),
        Ok(f) => {
            let rate = if rate == 0 { 48_000 } else { rate };
            format!(
                "{f} frames ({:.1} ms at {} kHz)",
                f64::from(f) * 1000.0 / f64::from(rate),
                f64::from(rate) / 1000.0
            )
        }
    }
}

fn holder_words(saved: &Saved) -> String {
    holder_name(&saved.buffer_by)
}

fn holder_name(by: &str) -> String {
    match by {
        "" | "studio" => "studio mode".into(),
        "you" => "you (by hand)".into(),
        "nirudaw" => "NIRUDAW".into(),
        "reaper" => "REAPER".into(),
        other => other.to_string(),
    }
}

/// "buffer: record size, chosen by NIRUDAW (held for recording)".
pub fn buffer_holder_line(saved: &Saved) -> String {
    let kind = match saved.buffer_kind.as_str() {
        "record" => "record size, ",
        "play" => "play size, ",
        _ => "",
    };
    format!(
        "buffer: {kind}chosen by {}{}",
        holder_words(saved),
        if saved.buffer_rec {
            " (held for recording)"
        } else {
            ""
        }
    )
}

/// `niructl studio buffer`: show or choose the forced buffer while
/// studio mode is on. The first line is always `buffer N` (frames;
/// 0: PipeWire's own) so a program can read it.
pub fn buffer(
    s: &Session,
    cfg: &StudioConfig,
    fx: &mut dyn Effects,
    ask: &BufferAsk,
) -> Result<Vec<String>> {
    let _guard = lock(&s.display);
    if s.switch()? != Some(true) {
        return Err("studio mode is off: the DAW's own buffer applies".into());
    }
    let Some(mut saved) = s.saved()? else {
        return Err("studio mode is off: the DAW's own buffer applies".into());
    };
    // 0.59.1: a holder that is gone (killed, crashed) holds nothing.
    if holder_gone(&saved, alive) {
        saved.buffer_rec = false;
        saved.buffer_pid = 0;
    }
    let (Some(rec), Some(play)) = (cfg.record_quantum(), cfg.play_quantum()) else {
        return Err(
            "studio mode leaves PipeWire's buffer alone ([studio] pipewire_quantum = 0)".into(),
        );
    };
    let pairs = fx.pw_settings().map_err(|e| e.to_string())?;
    let now = pw_value(&pairs, FORCE_QUANTUM);
    let rate = {
        let forced: u32 = pw_value(&pairs, FORCE_RATE).parse().unwrap_or(0);
        if forced != 0 {
            forced
        } else {
            pw_value(&pairs, "clock.rate").parse().unwrap_or(48_000)
        }
    };
    let sizes = format!(
        "record {rec} / play {play} frames ([studio] pipewire_quantum, pipewire_quantum_play)"
    );
    let by = ask.by.clone().unwrap_or_else(|| "you".into());
    if ask.what == BufferWhat::Show {
        let mut lines = vec![
            format!("buffer {now}"),
            format!("forced: {}", frames_words(&now, rate)),
        ];
        if saved.quantum.is_some() {
            lines.push(buffer_holder_line(&saved));
        }
        lines.push(sizes);
        return Ok(lines);
    }
    if ask.by.is_some() && !cfg.daw_buffer {
        return Err(
            format!("held: the buffer stays at {now} ([studio] daw_buffer = false)").into(),
        );
    }
    // Whoever records wins: a program's request does not take the buffer
    // from another one's recording (by hand, or --force, always does).
    let holder = saved.buffer_by.clone();
    if saved.buffer_rec
        && ask.by.is_some()
        && holder != by
        && !ask.force
        && !(ask.what == BufferWhat::Release)
    {
        let why = if holder == "you" {
            "you chose it for recording (niructl studio buffer play or release lets go)".to_string()
        } else {
            format!("{} records", holder_words(&saved))
        };
        return Err(format!("held: the buffer stays at {now} frames: {why}").into());
    }
    let (frames, kind) = match ask.what {
        BufferWhat::Show => unreachable!(),
        BufferWhat::Record => (rec, "record"),
        BufferWhat::Play => (play, "play"),
        BufferWhat::Frames(f) => (
            f,
            if f == rec {
                "record"
            } else if f == play {
                "play"
            } else {
                ""
            },
        ),
        BufferWhat::Toggle => {
            if now == rec.to_string() && rec != play {
                (play, "play")
            } else {
                (rec, "record")
            }
        }
        BufferWhat::Release => {
            if holder != by && ask.by.is_some() {
                // Not ours: nothing to let go but our project rate.
                if saved.held_rate.is_some() && saved.held_rate_by == by {
                    let line = let_go_rate(fx, &mut saved);
                    s.save(&saved)?;
                    return Ok(vec![
                        format!("buffer {now}"),
                        format!("left as it is: {}", buffer_holder_line(&saved)),
                        line,
                    ]);
                }
                return Ok(vec![
                    format!("buffer {now}"),
                    format!("left as it is: {}", buffer_holder_line(&saved)),
                ]);
            }
            (rec, "record")
        }
    };
    let value = frames.to_string();
    if now != value {
        fx.pw_set(FORCE_QUANTUM, &value)?;
        let _ = fx.pw_set(MARK_QUANTUM, &value);
    }
    let before = saved
        .quantum
        .as_ref()
        .map(|(b, _)| b.clone())
        .unwrap_or_else(|| now.clone());
    saved.quantum = Some((before, value.clone()));
    if ask.what == BufferWhat::Release {
        saved.buffer_by = "studio".into();
        saved.buffer_rec = false;
        saved.buffer_pid = 0;
    } else {
        saved.buffer_pid = if ask.by.is_some() {
            ask.pid.unwrap_or(0)
        } else {
            0
        };
        saved.buffer_by = by;
        // By hand, the record size holds for a recording (REAPER and
        // other DAWs that cannot ask); the play size lets go.
        saved.buffer_rec = ask.recording || (ask.by.is_none() && kind == "record");
    }
    saved.buffer_kind = kind.into();
    // 0.60 rate: the holder's project rate, or the old rate back.
    let rate_line = if ask.what == BufferWhat::Release {
        saved
            .held_rate
            .is_some()
            .then(|| let_go_rate(fx, &mut saved))
    } else {
        ask.rate.map(|r| {
            hold_rate(
                fx,
                &pairs,
                &mut saved,
                ask.by.as_deref().unwrap_or("you"),
                r,
            )
        })
    };
    s.save(&saved)?;
    let mut lines = vec![
        format!("buffer {value}"),
        format!("forced: {}", frames_words(&value, rate)),
        buffer_holder_line(&saved),
        sizes,
    ];
    lines.extend(rate_line);
    Ok(lines)
}

/// 0.60 rate: force PipeWire's rate to the holder's project rate `r`,
/// remembering the value before the first hold.
pub fn hold_rate(
    fx: &mut dyn Effects,
    pairs: &[(String, String)],
    saved: &mut Saved,
    who: &str,
    r: u32,
) -> String {
    let value = r.to_string();
    let now = pw_value(pairs, FORCE_RATE);
    let now = if now.is_empty() { "0".to_string() } else { now };
    if now != value {
        if let Err(e) = fx.pw_set(FORCE_RATE, &value) {
            return format!("rate: {e}");
        }
    }
    let before = match saved.held_rate.take() {
        Some((b, _)) => b,
        None => now,
    };
    saved.held_rate = Some((before.clone(), value.clone()));
    saved.held_rate_by = who.to_string();
    format!(
        "rate: {} {} (was {})",
        pw_describe(FORCE_RATE, &value),
        rate_whose(who),
        pw_describe(FORCE_RATE, &before)
    )
}

/// "for NIRUDAW's project", "chosen by you (by hand)".
fn rate_whose(who: &str) -> String {
    if who == "you" {
        "chosen by you (by hand)".into()
    } else {
        format!("for {}'s project", holder_name(who))
    }
}

/// 0.60 rate: the rate before the holder's project rate, back.
pub fn let_go_rate(fx: &mut dyn Effects, saved: &mut Saved) -> String {
    let Some((before, set)) = saved.held_rate.take() else {
        return String::new();
    };
    saved.held_rate_by.clear();
    pw_restore(fx, FORCE_RATE, &before, &set)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_round_trips_any_command_line() {
        let saved = Saved {
            auto: true,
            idle: true,
            dnd: true,
            picom: Some(vec![
                "/usr/bin/picom".into(),
                "--config".into(),
                "/home/n/my picom=1.conf".into(),
            ]),
            power: Some(("balanced".into(), "performance".into())),
            power_wait: true,
            quantum: Some(("0".into(), "256".into())),
            rate: Some(("44100".into(), "48000".into())),
            buffer_by: "nirudaw".into(),
            buffer_kind: "record".into(),
            buffer_rec: true,
            buffer_pid: 31337,
            held_rate: Some(("0".into(), "48000".into())),
            held_rate_by: "nirudaw".into(),
            notes: vec!["a note".into()],
        };
        assert_eq!(Saved::parse(&saved.format()), Some(saved));
        let empty = Saved::default();
        assert_eq!(Saved::parse(&empty.format()), Some(empty));
        assert_eq!(Saved::parse("auto=1\n"), None, "no version");
        assert_eq!(Saved::parse("version=1\npicom=zz\n"), None, "bad hex");
    }

    #[test]
    fn a_gone_holder_holds_nothing() {
        let mut saved = Saved {
            buffer_by: "nirudaw".into(),
            buffer_rec: true,
            buffer_pid: 4242,
            ..Saved::default()
        };
        assert!(holder_gone(&saved, |_| false));
        assert!(!holder_gone(&saved, |_| true));
        // Saved and read back.
        let back = Saved::parse(&saved.format()).unwrap();
        assert_eq!(back.buffer_pid, 4242);
        // No process id (an older NIRUDAW, by hand, studio's own): never.
        saved.buffer_pid = 0;
        assert!(!holder_gone(&saved, |_| false));
        for by in ["you", "studio", ""] {
            let s = Saved {
                buffer_by: by.into(),
                buffer_pid: 7,
                ..Saved::default()
            };
            assert!(!holder_gone(&s, |_| false), "{by}");
        }
        // This test's own process runs; a huge id does not.
        assert!(alive(std::process::id()));
        assert!(!alive(u32::MAX - 1));
    }

    #[test]
    fn studio_keeps_the_screensaver_off_by_default() {
        let d = StudioConfig::default();
        assert!(d.idle && !d.screensaver);
        let lock_only = StudioConfig {
            idle: false,
            ..StudioConfig::default()
        };
        assert!(idle_line(&lock_only).contains("plain blank"));
        let old = StudioConfig {
            idle: false,
            screensaver: true,
            ..StudioConfig::default()
        };
        assert!(idle_line(&old).contains("as usual"));
        let c: crate::config::Config =
            toml::from_str("[studio]\nidle = false\nscreensaver = true\n").unwrap();
        assert!(!c.studio.idle && c.studio.screensaver);
    }

    #[test]
    fn buffer_requests_parse() {
        let ask = BufferAsk::parse(&["record", "--by", "NIRUDAW", "--recording"]).unwrap();
        assert_eq!(ask.what, BufferWhat::Record);
        assert_eq!(ask.by.as_deref(), Some("nirudaw"));
        assert!(ask.recording && !ask.force);
        assert_eq!(BufferAsk::parse(&[]).unwrap().what, BufferWhat::Show);
        assert_eq!(
            BufferAsk::parse(&["256"]).unwrap().what,
            BufferWhat::Frames(256)
        );
        assert_eq!(BufferAsk::parse(&["mix"]).unwrap().what, BufferWhat::Play);
        assert!(BufferAsk::parse(&["300"]).is_err(), "not a power of two");
        assert!(BufferAsk::parse(&["8"]).is_err(), "too small");
        assert!(BufferAsk::parse(&["--by"]).is_err());
        assert!(BufferAsk::parse(&["--by", "you"]).is_err(), "not a program");
        assert_eq!(frames_words("128", 48_000), "128 frames (2.7 ms at 48 kHz)");
        assert_eq!(frames_words("0", 48_000), "PipeWire's own");
        let c = StudioConfig {
            pipewire_quantum: 128,
            ..StudioConfig::default()
        };
        assert_eq!(
            (c.record_quantum(), c.play_quantum()),
            (Some(128), Some(128))
        );
        let c = StudioConfig {
            pipewire_quantum_play: 256,
            ..c
        };
        assert_eq!(c.play_quantum(), Some(256));
        let off = StudioConfig {
            pipewire_quantum: 0,
            ..c
        };
        assert_eq!((off.record_quantum(), off.play_quantum()), (None, None));
        assert!(StudioConfig {
            pipewire_quantum_play: 300,
            ..StudioConfig::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn displays_compare_by_number() {
        assert!(same_display(":0", ":0.0"));
        assert!(same_display(":171", ":171"));
        assert!(!same_display(":0", ":171"));
        assert!(!same_display(":1", ":10"));
        assert!(!same_display("", ":0"));
        assert!(same_display("unix:3", ":3"));
    }

    #[test]
    fn studio_defaults_are_conservative() {
        let d = StudioConfig::default();
        assert!(d.idle && d.dnd && d.compositor);
        assert_eq!(d.power_profile(), Some("performance"));
        assert!(d.auto_enable, "a DAW window turns it on by default");
        assert_eq!(d.pipewire_quantum, 256);
        assert_eq!(d.pipewire_rate, 0, "the rate is kept by default");
        assert_eq!(d.power_profile_for("ac"), Some("performance"));
        assert_eq!(d.power_profile_for("unknown"), Some("performance"));
        assert_eq!(d.power_profile_for("battery"), None, "battery keeps");
        assert!(d.validate().is_ok());
        assert!(d.is_daw("reaper\0REAPER\0"));
        assert!(!d.is_daw("kitty\0kitty\0"));
        // Other DAWs and plugin hosts, whole names only: never a browser or
        // a terminal that happens to contain one of the words.
        assert!(d.is_daw("bitwig-studio\0Bitwig Studio\0"));
        assert!(d.is_daw("ardour_ardour\0Ardour\0"));
        assert!(d.is_daw("carla\0Carla\0"));
        // NIRUDAW names its window "nirudaw" (instance and class).
        assert!(d.is_daw("nirudaw\0nirudaw\0"));
        // ML Studio (the owner's third DAW) names its window "ml-studio".
        assert!(d.is_daw("ml-studio\0ml-studio\0"));
        assert!(!d.is_daw("helium\0Helium\0"));
        assert!(!d.is_daw("carla-notes\0Notes\0"));
        assert!(d.daw_opaque, "DAW windows are opaque by default");
        let set: StudioConfig =
            toml::from_str("daw_classes = [\"REAPER\"]\ndaw_opaque = false\n").unwrap();
        assert!(!set.daw_opaque && set.is_daw("REAPER\0REAPER\0"));
        assert!(
            !set.is_daw("ardour\0Ardour\0"),
            "a list replaces the defaults"
        );
        let keep = StudioConfig {
            power_profile: "keep".into(),
            ..d.clone()
        };
        assert_eq!(keep.power_profile(), None);
        let none = StudioConfig {
            daw_classes: Vec::new(),
            ..d
        };
        assert!(!none.is_daw("reaper\0REAPER\0"));
    }
    /// PipeWire's settings metadata in memory.
    #[derive(Default)]
    struct FakePw {
        values: Vec<(String, String)>,
        sets: Vec<(String, String)>,
        missing: bool,
    }

    impl Effects for FakePw {
        fn dnd_is_on(&mut self) -> Option<bool> {
            None
        }
        fn dnd_apply(&mut self, _on: bool) -> Result<()> {
            Ok(())
        }
        fn power(&mut self) -> std::result::Result<(String, Vec<String>), String> {
            Err("none".into())
        }
        fn set_power(&mut self, _profile: &str) -> Result<()> {
            Ok(())
        }
        fn pw_settings(&mut self) -> std::result::Result<Vec<(String, String)>, String> {
            if self.missing {
                return Err("pw-metadata (PipeWire) is not installed".into());
            }
            Ok(self.values.clone())
        }
        fn pw_set(&mut self, key: &str, value: &str) -> Result<()> {
            self.sets.push((key.into(), value.into()));
            self.values.retain(|(k, _)| k != key);
            self.values.push((key.into(), value.into()));
            Ok(())
        }
    }

    fn get(fx: &FakePw, key: &str) -> String {
        pw_value(&fx.values, key)
    }

    #[test]
    fn a_holder_gets_its_project_rate_and_gives_it_back() {
        // A player left PipeWire's rate unforced at 44.1 kHz.
        let mut fx = FakePw {
            values: vec![
                ("clock.rate".into(), "44100".into()),
                (FORCE_RATE.into(), "0".into()),
            ],
            ..FakePw::default()
        };
        let mut saved = Saved::default();
        let pairs = fx.values.clone();
        let line = hold_rate(&mut fx, &pairs, &mut saved, "nirudaw", 48_000);
        assert_eq!(get(&fx, FORCE_RATE), "48000");
        assert_eq!(
            line,
            "rate: 48000 Hz for NIRUDAW's project (was PipeWire's own)"
        );
        assert_eq!(saved.held_rate, Some(("0".into(), "48000".into())));
        // It round trips the state file.
        let back = Saved::parse(&saved.format()).unwrap();
        assert_eq!(back.held_rate, saved.held_rate);
        assert_eq!(back.held_rate_by, "nirudaw");
        // Asking again keeps the rate from before the first hold.
        let pairs = fx.values.clone();
        hold_rate(&mut fx, &pairs, &mut saved, "nirudaw", 96_000);
        assert_eq!(saved.held_rate, Some(("0".into(), "96000".into())));
        // Letting go: PipeWire's own again, nothing left in the state.
        let line = let_go_rate(&mut fx, &mut saved);
        assert_eq!(get(&fx, FORCE_RATE), "0");
        assert!(line.contains("PipeWire's own again"), "{line}");
        assert!(saved.held_rate.is_none() && saved.held_rate_by.is_empty());
        assert!(Saved::parse(&saved.format()).unwrap().held_rate.is_none());
        // Someone forced another rate meanwhile: left as it is.
        let pairs = fx.values.clone();
        hold_rate(&mut fx, &pairs, &mut saved, "nirudaw", 48_000);
        fx.pw_set(FORCE_RATE, "88200").unwrap();
        let line = let_go_rate(&mut fx, &mut saved);
        assert!(line.contains("left as it is"), "{line}");
        assert_eq!(get(&fx, FORCE_RATE), "88200");
    }

    #[test]
    fn a_held_rate_is_forced_again_after_a_pipewire_restart() {
        let saved = Saved {
            rate: Some(("0".into(), "44100".into())),
            held_rate: Some(("44100".into(), "48000".into())),
            held_rate_by: "nirudaw".into(),
            ..Saved::default()
        };
        let mut fx = FakePw {
            values: vec![(FORCE_RATE.into(), "0".into())],
            ..FakePw::default()
        };
        pw_reforce(&saved, &mut fx).unwrap();
        assert_eq!(get(&fx, FORCE_RATE), "48000", "the holder's rate wins");
    }

    #[test]
    fn buffer_rates_are_read() {
        assert_eq!(buffer_rate(Some("48000")), Some(48_000));
        assert_eq!(buffer_rate(Some(" 44100\n")), Some(44_100));
        assert_eq!(buffer_rate(Some("0")), None);
        assert_eq!(buffer_rate(Some("fast")), None);
        assert_eq!(buffer_rate(Some("5")), None);
        assert_eq!(buffer_rate(None), None);
    }

    #[test]
    fn a_restarted_pipewire_gets_the_forced_buffer_again() {
        let saved = Saved {
            quantum: Some(("0".into(), "128".into())),
            rate: Some(("0".into(), "48000".into())),
            ..Saved::default()
        };
        // PipeWire started again: its settings say 0 again.
        let mut fx = FakePw {
            values: vec![
                (FORCE_QUANTUM.into(), "0".into()),
                (FORCE_RATE.into(), "0".into()),
            ],
            ..FakePw::default()
        };
        let lines = pw_reforce(&saved, &mut fx).unwrap();
        assert_eq!(get(&fx, FORCE_QUANTUM), "128");
        assert_eq!(get(&fx, FORCE_RATE), "48000");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("128 frames again"), "{lines:?}");
        // Forced already: nothing to do, nothing said.
        fx.sets.clear();
        assert!(pw_reforce(&saved, &mut fx).unwrap().is_empty());
        assert!(fx.sets.is_empty());
        // Someone chose 512 meanwhile: left alone.
        fx.values = vec![
            (FORCE_QUANTUM.into(), "512".into()),
            (FORCE_RATE.into(), "48000".into()),
        ];
        let lines = pw_reforce(&saved, &mut fx).unwrap();
        assert!(fx.sets.is_empty());
        assert!(lines[0].contains("left as it is"), "{lines:?}");
        // Studio mode forced nothing: nothing to ask PipeWire.
        let mut none = FakePw {
            missing: true,
            ..FakePw::default()
        };
        assert!(pw_reforce(&Saved::default(), &mut none).unwrap().is_empty());
        // PipeWire not there yet: the caller tries again.
        assert!(pw_reforce(&saved, &mut none).is_err());
    }

    #[test]
    fn the_pipewire_daemon_is_found_by_its_process() {
        let dir = std::env::temp_dir().join(format!("niruwm-pwpid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let uid = unsafe { libc::getuid() };
        for (pid, comm, argv) in [
            (
                "700",
                "pipewire",
                "/usr/bin/pipewire\0-c\0filter-chain.conf\0",
            ),
            ("701", "pipewire-pulse", "/usr/bin/pipewire-pulse\0"),
            ("702", "pipewire", "/usr/bin/pipewire\0"),
            ("bus", "pipewire", ""),
        ] {
            let d = dir.join(pid);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(d.join("cmdline"), argv).unwrap();
            std::fs::write(
                d.join("status"),
                format!("Name:\t{comm}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
            )
            .unwrap();
        }
        assert_eq!(pipewire_pid(&dir, uid), Some(702));
        assert_eq!(pipewire_pid(&dir, uid + 1), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pw_metadata_output_is_read() {
        let text = "Found \"settings\" metadata 32\n\
            update: id:0 key:'clock.rate' value:'48000' type:''\n\
            update: id:0 key:'clock.force-quantum' value:'0' type:''\n\
            update: id:0 key:'clock.force-rate' value:'' type:''\n";
        let pairs = parse_pw_metadata(text);
        assert_eq!(pairs.len(), 3);
        assert_eq!(pw_value(&pairs, FORCE_QUANTUM), "0");
        assert_eq!(pw_value(&pairs, "clock.rate"), "48000");
        assert_eq!(pw_value(&pairs, FORCE_RATE), "0", "empty means not forced");
        assert_eq!(pw_value(&[], FORCE_QUANTUM), "0");
    }

    #[test]
    fn the_quantum_is_forced_and_put_back_exactly() {
        let cfg = StudioConfig {
            pipewire_rate: 48000,
            ..StudioConfig::default()
        };
        let mut fx = FakePw {
            values: vec![
                (FORCE_QUANTUM.into(), "0".into()),
                (FORCE_RATE.into(), "44100".into()),
            ],
            ..FakePw::default()
        };
        let mut saved = Saved::default();
        pw_force(&cfg, &mut fx, &mut saved);
        assert_eq!(saved.quantum, Some(("0".into(), "256".into())));
        assert_eq!(saved.rate, Some(("44100".into(), "48000".into())));
        assert_eq!(get(&fx, FORCE_QUANTUM), "256");
        let saved = Saved::parse(&saved.format()).unwrap();
        let (b, n) = saved.quantum.clone().unwrap();
        assert_eq!(
            pw_restore(&mut fx, FORCE_QUANTUM, &b, &n),
            "PipeWire buffer: PipeWire's own again"
        );
        let (b, n) = saved.rate.clone().unwrap();
        assert_eq!(
            pw_restore(&mut fx, FORCE_RATE, &b, &n),
            "PipeWire rate: 44100 Hz again"
        );
        assert_eq!(get(&fx, FORCE_QUANTUM), "0");
        assert_eq!(get(&fx, FORCE_RATE), "44100");
    }

    #[test]
    fn a_quantum_changed_meanwhile_is_left_alone() {
        let cfg = StudioConfig::default();
        let mut fx = FakePw::default();
        let mut saved = Saved::default();
        pw_force(&cfg, &mut fx, &mut saved);
        assert_eq!(saved.quantum, Some(("0".into(), "256".into())));
        assert!(saved.rate.is_none(), "the rate is kept by default");
        fx.values = vec![(FORCE_QUANTUM.into(), "128".into())];
        fx.sets.clear();
        let (b, n) = saved.quantum.unwrap();
        assert_eq!(
            pw_restore(&mut fx, FORCE_QUANTUM, &b, &n),
            "PipeWire buffer: changed to 128 frames meanwhile; left as it is"
        );
        assert!(fx.sets.is_empty());
        // Already forced to the same value: nothing to undo later.
        let mut saved = Saved::default();
        fx.values = vec![(FORCE_QUANTUM.into(), "256".into())];
        pw_force(&cfg, &mut fx, &mut saved);
        assert!(saved.quantum.is_none());
        assert!(saved.notes[0].contains("already forced to 256 frames"));
        // Keep: nothing is asked at all; no PipeWire: a note, never an error.
        let keep = StudioConfig {
            pipewire_quantum: 0,
            ..StudioConfig::default()
        };
        let mut none = FakePw {
            missing: true,
            ..FakePw::default()
        };
        let mut saved = Saved::default();
        pw_force(&keep, &mut none, &mut saved);
        assert!(saved.notes.is_empty() && none.sets.is_empty());
        pw_force(&cfg, &mut none, &mut saved);
        assert_eq!(
            saved.notes,
            vec!["PipeWire: pw-metadata (PipeWire) is not installed"]
        );
        assert!(pw_restore(&mut none, FORCE_QUANTUM, "0", "256").contains("not installed"));
    }

    #[test]
    fn the_power_profile_follows_the_source() {
        let d = StudioConfig::default();
        assert_eq!(power_target(&d, "ac"), (Some("performance"), None));
        assert_eq!(power_target(&d, "unknown"), (Some("performance"), None));
        let (target, note) = power_target(&d, "battery");
        assert_eq!(target, None);
        assert!(note.unwrap().contains("power_profile_battery"));
        let both = StudioConfig {
            power_profile_battery: "balanced".into(),
            ..d.clone()
        };
        assert_eq!(power_target(&both, "battery"), (Some("balanced"), None));
        let keep = StudioConfig {
            power_profile: "keep".into(),
            ..d
        };
        assert_eq!(
            power_target(&keep, "battery"),
            (None, None),
            "no note when AC keeps too"
        );
    }

    #[test]
    fn bad_pipewire_values_are_refused() {
        for (q, r, ok) in [
            (256, 0, true),
            (0, 0, true),
            (16, 192000, true),
            (8192, 44100, true),
            (300, 0, false),
            (8, 0, false),
            (16384, 0, false),
            (256, 44000, false),
        ] {
            let cfg = StudioConfig {
                pipewire_quantum: q,
                pipewire_rate: r,
                ..StudioConfig::default()
            };
            assert_eq!(cfg.validate().is_ok(), ok, "{q} {r}");
        }
        let text = "[studio]\npipewire_quantum = 300\n";
        let err = crate::config::Config::from_text(text)
            .unwrap_err()
            .to_string();
        assert!(err.contains("pipewire_quantum"), "{err}");
        let text = "[studio]\npipewire_rate = 12345\n";
        assert!(crate::config::Config::from_text(text).is_err());
        let text = "[studio]\npipewire_quantum = 128\npipewire_rate = 96000\npower_profile_battery = \"balanced\"\n";
        let c = crate::config::Config::from_text(text).unwrap();
        assert_eq!(c.studio.pipewire_quantum, 128);
        assert!(c.studio.auto_enable);
    }

    #[test]
    fn notes_name_the_governor_service_and_sleepy_usb_audio() {
        let dir = std::env::temp_dir().join(format!("niruwm-studio-hw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (sys, root) = (dir.join("sys"), dir.join("root"));
        assert!(hardware_notes(&sys, &root).is_empty(), "nothing there");
        let usb = sys.join("bus/usb/devices");
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        // A device with two audio interfaces set to autosuspend (named once),
        // one kept awake, a keyboard (class 03) and an audio device without
        // a product name.
        write(usb.join("3-6:1.0/bInterfaceClass"), "01\n");
        write(usb.join("3-6:1.1/bInterfaceClass"), "01\n");
        write(usb.join("3-6/power/control"), "auto\n");
        write(usb.join("3-6/product"), "RODE NT-USB\n");
        write(usb.join("3-7:1.0/bInterfaceClass"), "01\n");
        write(usb.join("3-7/power/control"), "on\n");
        write(usb.join("3-8:1.0/bInterfaceClass"), "03\n");
        write(usb.join("3-8/power/control"), "auto\n");
        write(usb.join("3-9:1.2/bInterfaceClass"), "01\n");
        write(usb.join("3-9/power/control"), "auto\n");
        write(root.join("etc/sv/reaper-governor/run"), "#!/bin/sh\n");
        let notes = hardware_notes(&sys, &root);
        assert_eq!(
            notes,
            vec![
                "CPU governor: kept by reaper-suite (reaper-governor)".to_string(),
                "USB audio: RODE NT-USB may autosuspend; reaper-suite --tune keeps USB audio interfaces awake".into(),
                "USB audio: 3-9 may autosuspend; reaper-suite --tune keeps USB audio interfaces awake".into(),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn old_records_without_pipewire_parse() {
        let old = "version=1\nauto=1\nidle=1\ndnd=0\npower_prev=balanced\npower_set=performance\n";
        let saved = Saved::parse(old).unwrap();
        assert!(saved.quantum.is_none() && saved.rate.is_none());
        assert_eq!(saved.power, Some(("balanced".into(), "performance".into())));
        let half = Saved::parse("version=1\nquantum_prev=0\n").unwrap();
        assert!(half.quantum.is_none(), "a pair needs both halves");
    }

    const HEADER: &str =
        "S   ID  QUANT   RATE    WAIT    BUSY   W/Q   B/Q  ERR FORMAT           NAME";

    fn refresh(errors: u64, follower_errors: u64) -> Vec<String> {
        vec![
            HEADER.to_string(),
            "S   28      0      0    ---     ---   ---   ---     0                  Dummy-Driver".into(),
            format!("R   49    256  48000  20.3us   8.4us  0.00  0.00 {errors:>4}    S32LE 2 48000 alsa_output.usb-Focusrite_Scarlett_4i4"),
            format!("R   57      0      0   9.8us   4.3us  0.00  0.00 {follower_errors:>4}    F32LE 2 48000  + REAPER"),
        ]
    }

    #[test]
    fn pw_top_rows_are_read_and_followers_left_out() {
        let rows = refresh(7, 9);
        assert!(is_pw_top_header(&rows[0]));
        assert!(!is_pw_top_header(&rows[2]));
        assert_eq!(parse_pw_top_row(&rows[0]), None, "the header");
        let idle = parse_pw_top_row(&rows[1]).unwrap();
        assert_eq!((idle.id, idle.quantum, idle.errors), (28, 0, 0));
        assert_eq!(idle.name, "Dummy-Driver");
        let driver = parse_pw_top_row(&rows[2]).unwrap();
        assert_eq!(
            driver,
            DriverRow {
                id: 49,
                quantum: 256,
                rate: 48000,
                errors: 7,
                name: "alsa_output.usb-Focusrite_Scarlett_4i4".into(),
            }
        );
        assert_eq!(parse_pw_top_row(&rows[3]), None, "a follower");
        assert_eq!(parse_pw_top_row(""), None);
        assert_eq!(parse_pw_top_row("Can't connect: Host is down"), None);
    }

    /// One refresh of `pw-top -b` at `at` seconds; the notice it made.
    fn feed(
        counter: &mut XrunCounter,
        start: Instant,
        at: u64,
        errors: u64,
        profile: Option<&str>,
    ) -> Option<XrunNotice> {
        // No grace time here: these tests count from the first refresh.
        let cfg = StudioConfig {
            xrun_grace_seconds: 0,
            ..StudioConfig::default()
        };
        let now = start + Duration::from_secs(at);
        let mut said = None;
        for line in refresh(errors, errors) {
            if let Some((count, row)) = counter.line(&line, now, &cfg) {
                said = Some(xrun_notice(count, &cfg, &row, profile));
            }
        }
        said
    }

    #[test]
    fn repeated_xruns_update_one_warning_until_it_is_dismissed() {
        let mut counter = XrunCounter::default();
        let start = Instant::now();
        let mut notices = Vec::new();
        let run = |counter: &mut XrunCounter, at: u64, errors: u64| {
            feed(counter, start, at, errors, Some("balanced"))
        };
        // A baseline of 40 (counted before studio mode) is never reported.
        notices.extend(run(&mut counter, 0, 40));
        notices.extend(run(&mut counter, 1, 40));
        assert_eq!(counter.total, 0);
        // Three in 30 s is not more than the limit.
        notices.extend(run(&mut counter, 2, 41));
        notices.extend(run(&mut counter, 10, 43));
        notices.extend(run(&mut counter, 11, 43));
        assert_eq!(counter.total, 3);
        assert!(notices.is_empty());
        // The fourth one, within 30 s of the first: a notice (seen at the
        // next refresh's header).
        notices.extend(run(&mut counter, 20, 44));
        notices.extend(run(&mut counter, 21, 44));
        assert_eq!(notices.len(), 1, "{notices:?}");
        let notice = &notices[0];
        assert_eq!(notice.summary, "Audio dropouts: 4 xruns in 30 s");
        assert!(
            notice.body.contains("256 frames at 48000 Hz (5.3 ms)"),
            "{}",
            notice.body
        );
        assert!(
            notice.body.contains("pipewire_quantum_play = 512"),
            "{}",
            notice.body
        );
        assert!(
            notice.body.contains("power profile is balanced"),
            "{}",
            notice.body
        );
        assert_eq!(
            notice.text(),
            format!("Audio dropouts: 4 xruns in 30 s\n{}", notice.body)
        );
        // A refresh without new xruns says nothing; the next ones update
        // the count (one warning, new text).
        notices.extend(run(&mut counter, 22, 44));
        assert_eq!(notices.len(), 1);
        notices.extend(run(&mut counter, 23, 46));
        notices.extend(run(&mut counter, 24, 46));
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[1].summary, "Audio dropouts: 6 xruns in 30 s");
        // Dismissed: the xruns so far no longer count, a single new one is
        // under the limit.
        counter.forget();
        notices.extend(run(&mut counter, 25, 47));
        notices.extend(run(&mut counter, 26, 47));
        assert_eq!(notices.len(), 2, "after dismiss");
        notices.extend(run(&mut counter, 27, 51));
        notices.extend(run(&mut counter, 28, 51));
        assert_eq!(notices.len(), 3, "a new burst after dismiss");
        assert_eq!(notices[2].summary, "Audio dropouts: 5 xruns in 30 s");
        // The window moves on: old xruns stop counting.
        notices.extend(run(&mut counter, 100, 52));
        notices.extend(run(&mut counter, 101, 52));
        assert_eq!(notices.len(), 3);
    }

    /// One refresh with one driver row of this quantum and count.
    fn refresh_at(quantum: u32, errors: u64) -> Vec<String> {
        vec![
            HEADER.to_string(),
            format!("R   58   {quantum:>4}  48000  12.3us   6.1us  0.05  0.02 {errors:>4}    S32LE 2 48000 alsa_output.usb-Focusrite_Scarlett_4i4"),
        ]
    }

    fn feed_q(
        counter: &mut XrunCounter,
        start: Instant,
        at: u64,
        quantum: u32,
        errors: u64,
        cfg: &StudioConfig,
    ) -> usize {
        // The rows count at the next refresh's header (the next call).
        let now = start + Duration::from_secs(at);
        let mut said = 0;
        for line in refresh_at(quantum, errors) {
            said += counter.line(&line, now, cfg).iter().count();
        }
        said
    }

    #[test]
    fn xruns_while_the_quantum_switches_do_not_count() {
        let cfg = StudioConfig::default();
        assert_eq!(cfg.xrun_grace_seconds, 10);
        let start = Instant::now();
        let mut c = XrunCounter::default();
        // Studio mode just forced 128 frames: 12 xruns in the first
        // seconds are the switch, not trouble.
        let mut said = feed_q(&mut c, start, 0, 256, 0, &cfg);
        said += feed_q(&mut c, start, 1, 128, 6, &cfg);
        said += feed_q(&mut c, start, 3, 128, 12, &cfg);
        said += feed_q(&mut c, start, 9, 128, 12, &cfg);
        assert_eq!(said, 0);
        assert_eq!((c.total, c.settled), (0, 12));
        // After the grace time they count again.
        said += feed_q(&mut c, start, 12, 128, 17, &cfg);
        said += feed_q(&mut c, start, 13, 128, 17, &cfg);
        assert_eq!(said, 1, "five real xruns are more than the limit");
        assert_eq!(c.total, 5);
        // A DAW opens its device with another buffer later: that driver
        // settles again, then counts.
        let mut c2 = XrunCounter::default();
        let mut said2 = feed_q(&mut c2, start, 0, 256, 0, &cfg);
        said2 += feed_q(&mut c2, start, 60, 256, 0, &cfg);
        said2 += feed_q(&mut c2, start, 61, 64, 9, &cfg);
        said2 += feed_q(&mut c2, start, 65, 64, 9, &cfg);
        assert_eq!((said2, c2.total, c2.settled), (0, 0, 9));
        said2 += feed_q(&mut c2, start, 75, 64, 14, &cfg);
        said2 += feed_q(&mut c2, start, 76, 64, 14, &cfg);
        assert_eq!((said2, c2.total), (1, 5));
        // Grace 0: everything counts from the start.
        let cfg0 = StudioConfig {
            xrun_grace_seconds: 0,
            ..StudioConfig::default()
        };
        let mut c3 = XrunCounter::default();
        let mut said3 = feed_q(&mut c3, start, 0, 256, 0, &cfg0);
        said3 += feed_q(&mut c3, start, 1, 128, 6, &cfg0);
        said3 += feed_q(&mut c3, start, 2, 128, 6, &cfg0);
        assert_eq!((said3, c3.total, c3.settled), (1, 6, 0));
    }

    #[test]
    fn xruns_spread_out_or_on_a_restarted_driver_say_nothing() {
        let mut counter = XrunCounter::default();
        let start = Instant::now();
        let mut said = 0;
        // One xrun every 20 s: never more than 3 in 30 s.
        for i in 0..20 {
            said += feed(&mut counter, start, i * 20, i, None).iter().count();
        }
        said += feed(&mut counter, start, 400, 19, None).iter().count();
        // The driver restarted: its count goes back to 0, then 2.
        said += feed(&mut counter, start, 440, 0, None).iter().count();
        said += feed(&mut counter, start, 441, 2, None).iter().count();
        said += feed(&mut counter, start, 442, 2, None).iter().count();
        assert_eq!(said, 0);
        assert_eq!(counter.total, 19 + 2);
    }

    #[test]
    fn the_advice_fits_the_buffer() {
        let row = |quantum, rate| DriverRow {
            id: 1,
            quantum,
            rate,
            errors: 0,
            name: String::new(),
        };
        let small = xrun_advice(&row(64, 48000), Some("performance"));
        assert!(
            small.contains("128 frames") && !small.contains("power profile"),
            "{small}"
        );
        let large = xrun_advice(&row(2048, 48000), None);
        assert!(large.contains("already large"), "{large}");
        let unknown = xrun_advice(&row(0, 0), None);
        assert!(
            unknown.contains("512 frames") && unknown.starts_with("Try"),
            "{unknown}"
        );
    }

    /// Studio mode's state on a pretend root window, with the power
    /// profile and source in memory.
    #[derive(Default)]
    struct FakePower {
        source: String,
        active: String,
        sets: Vec<String>,
        notices: Vec<(String, String)>,
    }

    impl Effects for FakePower {
        fn dnd_is_on(&mut self) -> Option<bool> {
            None
        }
        fn dnd_apply(&mut self, _on: bool) -> Result<()> {
            Ok(())
        }
        fn power(&mut self) -> std::result::Result<(String, Vec<String>), String> {
            Ok((
                self.active.clone(),
                vec![
                    "power-saver".into(),
                    "balanced".into(),
                    "performance".into(),
                ],
            ))
        }
        fn set_power(&mut self, profile: &str) -> Result<()> {
            self.sets.push(profile.into());
            self.active = profile.into();
            Ok(())
        }
        fn power_source(&mut self) -> String {
            self.source.clone()
        }
        fn notify(&mut self, summary: &str, body: &str) {
            self.notices.push((summary.into(), body.into()));
        }
    }

    #[test]
    fn on_battery_the_profile_waits_for_the_charger_and_asks_once() {
        let cfg = StudioConfig::default();
        let mut fx = FakePower {
            source: "battery".into(),
            active: "balanced".into(),
            ..FakePower::default()
        };
        let (target, note) = power_target(&cfg, &fx.power_source());
        assert_eq!(target, None);
        assert!(note.unwrap().contains("once the charger is plugged in"));
        // What `on` does on battery, without an X server.
        let mut saved = Saved {
            power_wait: true,
            ..Saved::default()
        };
        fx.notify(CHARGER_SUMMARY, &charger_body("performance"));
        assert!(fx.sets.is_empty(), "nothing switched on battery");
        assert_eq!(fx.notices.len(), 1);
        assert!(fx.notices[0].1.contains("switches to performance"));
        // Plugged in: the AC profile, recorded for `off`.
        fx.source = "ac".into();
        select_power("performance", &mut fx, &mut saved);
        assert_eq!(saved.power, Some(("balanced".into(), "performance".into())));
        assert_eq!(fx.sets, vec!["performance".to_string()]);
        let back = Saved::parse(&saved.format()).unwrap();
        assert!(back.power_wait);
        // Already there: nothing to put back later.
        let mut again = Saved::default();
        select_power("performance", &mut fx, &mut again);
        assert!(again.power.is_none());
        assert_eq!(again.notes, vec!["power profile was already performance"]);
    }

    #[test]
    fn xrun_settings_are_checked() {
        let d = StudioConfig::default();
        assert!(d.battery_notice && d.xrun_watch);
        assert_eq!((d.xrun_limit, d.xrun_window_seconds), (3, 30));
        for (text, ok) in [
            ("xrun_limit = 0\n", true),
            ("xrun_limit = 1001\n", false),
            ("xrun_window_seconds = 4\n", false),
            ("xrun_window_seconds = 600\n", true),
            ("xrun_grace_seconds = 0\n", true),
            ("xrun_grace_seconds = 120\n", true),
            ("xrun_grace_seconds = 121\n", false),
            ("xrun_watch = false\nbattery_notice = false\n", true),
        ] {
            let cfg = crate::config::Config::from_text(&format!("[studio]\n{text}"));
            assert_eq!(cfg.is_ok(), ok, "{text}");
        }
    }
}
