//! `niructl session`: one daemon for the session's watchers.
//!
//! Before NIRUWM 0.40 the session ran five helpers: `niructl nightlight
//! watch` (a look every 5 s), `niructl powerprofile watch` (5 s), `niructl
//! display watch`, `niructl place watch`, and a shell pipeline of
//! `systemd-inhibit` / `elogind-inhibit`, `dbus-monitor` and `grep` that
//! locked the screen before suspend. This is all of them in one process
//! that sleeps in a single `poll` and wakes only for a reason:
//!
//! - kernel uevents (netlink) for the power source and display hotplug;
//! - route netlink for places;
//! - RandR and root-property events on one X connection;
//! - inotify for config edits (and a test fixture's power supply);
//! - one `CLOCK_REALTIME` timerfd for the night light's next change (it
//!   also fires after a resume and when the clock is set), and one
//!   `CLOCK_MONOTONIC` timerfd for short settle delays;
//! - the system bus for logind's `PrepareForSleep`, with a delay inhibitor
//!   taken through D-Bus (`nirudbus`), so the lock is up before the
//!   machine sleeps, exactly as the shell pipeline did.
//!
//! Each part keeps the lock or PID file its old command used, so a legacy
//! `niructl display watch` (an older session script, `nirux doctor --fix`)
//! sees it as running. The old commands still work and run this same code
//! with one part.
//!
//! While studio mode is on (`niructl studio`), the `studio` part switches to
//! the AC power profile when the charger is plugged in, and watches PipeWire
//! for xruns through one `pw-top -b` (see `StudioWatch`).
//!
//! The daemon also owns frugal mode: on battery (`[battery] frugal`, on by
//! default) it sets the root property `_NIRUX_FRUGAL` (NIRUBAR stops the
//! title scroll; NIRUSCREENSAVER and NIRULOCK pick a still scene only with
//! their own `battery_saver = true`) and stops the compositor unless
//! `[battery] frugal_compositor = false`; on AC all of it comes back.

use super::*;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::SystemTime;

/// One job of the daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Nightlight,
    Power,
    Display,
    Place,
    SleepLock,
    Frugal,
    Studio,
}

impl Part {
    const ALL: [Part; 7] = [
        Part::Nightlight,
        Part::Power,
        Part::Display,
        Part::Place,
        Part::SleepLock,
        Part::Frugal,
        Part::Studio,
    ];

    fn name(self) -> &'static str {
        match self {
            Part::Nightlight => "nightlight",
            Part::Power => "power",
            Part::Display => "display",
            Part::Place => "place",
            Part::SleepLock => "sleep-lock",
            Part::Frugal => "frugal",
            Part::Studio => "studio",
        }
    }

    fn parse(name: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// How often the power source is looked at even without a uevent, in case
/// firmware does not send one. Only on machines with a battery.
const POWER_SAFETY: Duration = Duration::from_secs(60);
/// A part whose lock another process holds is tried again this often.
const PART_RETRY: Duration = Duration::from_secs(60);
/// Longest night-light sleep, so a daylight-saving change is caught.
const NIGHTLIGHT_MAX_SLEEP: Duration = Duration::from_secs(3600);
/// The night light's step while a glide is under way (as before 0.40).
const NIGHTLIGHT_STEP: Duration = Duration::from_secs(30);

fn log(msg: impl std::fmt::Display) {
    eprintln!("niructl: session: {msg}");
}

/// A short, file-name-safe key for this display.
fn display_key() -> String {
    use sha2::{Digest, Sha256};
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let key = format!("{:x}", Sha256::digest(display.as_bytes()));
    key[..16].to_string()
}

/// This session's display (the shield's state file is per display).
fn display_name() -> String {
    std::env::var("DISPLAY").unwrap_or_default()
}

fn runtime_dir() -> PathBuf {
    power_auto_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(state_dir)
}

fn session_pid_path() -> PathBuf {
    state_dir().join(format!("session-{}.pid", display_key()))
}

fn status_path() -> PathBuf {
    runtime_dir().join(format!("session-{}.status", display_key()))
}

fn part_lock(name: &str) -> std::io::Result<Option<fs::File>> {
    let dir = runtime_dir();
    fs::create_dir_all(&dir)?;
    let display: String = std::env::var("DISPLAY")
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    acquire_lock_at(&dir.join(format!("{name}-{display}.lock")))
}

/// Why a part did not start.
#[derive(Debug)]
enum StartError {
    /// Another process runs it (an old single-purpose watcher).
    Busy(String),
    Failed(String),
}

impl From<String> for StartError {
    fn from(e: String) -> Self {
        StartError::Failed(e)
    }
}

impl From<&str> for StartError {
    fn from(e: &str) -> Self {
        StartError::Failed(e.to_string())
    }
}

type Started<T> = std::result::Result<Option<T>, StartError>;

// ── Small Linux helpers ────────────────────────────────────────────────────

fn timerfd(clock: libc::clockid_t) -> Option<OwnedFd> {
    // SAFETY: plain syscall; the result is checked.
    let fd = unsafe { libc::timerfd_create(clock, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK) };
    // SAFETY: a new descriptor nothing else owns.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

fn timespec(d: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: d.as_secs().try_into().unwrap_or(i64::MAX as _),
        tv_nsec: d.subsec_nanos() as libc::c_long,
    }
}

/// Arm a monotonic timer to fire once after `after` (None disarms).
fn arm_relative(fd: &OwnedFd, after: Option<Duration>) {
    let value = match after {
        // Zero disarms a timerfd; a due deadline fires in one nanosecond.
        Some(d) => timespec(d.max(Duration::from_nanos(1))),
        None => timespec(Duration::ZERO),
    };
    let spec = libc::itimerspec {
        it_interval: timespec(Duration::ZERO),
        it_value: value,
    };
    // SAFETY: a valid timerfd and spec.
    unsafe { libc::timerfd_settime(fd.as_raw_fd(), 0, &spec, std::ptr::null_mut()) };
}

/// Arm a realtime timer at the wall-clock time `at`; it is cancelled (the
/// read fails with ECANCELED) when someone sets the clock.
fn arm_realtime(fd: &OwnedFd, at: Option<SystemTime>) {
    const TFD_TIMER_CANCEL_ON_SET: libc::c_int = 1 << 1;
    let value = match at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()) {
        Some(d) => timespec(d.max(Duration::from_nanos(1))),
        None => timespec(Duration::ZERO),
    };
    let spec = libc::itimerspec {
        it_interval: timespec(Duration::ZERO),
        it_value: value,
    };
    // SAFETY: a valid timerfd and spec.
    unsafe {
        libc::timerfd_settime(
            fd.as_raw_fd(),
            libc::TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET,
            &spec,
            std::ptr::null_mut(),
        )
    };
}

/// Read a timerfd; true when it fired or was cancelled by a clock change.
fn drain_timer(fd: &OwnedFd) -> bool {
    let mut count = 0u64;
    // SAFETY: reading 8 bytes into a u64.
    let n = unsafe {
        libc::read(
            fd.as_raw_fd(),
            &mut count as *mut u64 as *mut libc::c_void,
            8,
        )
    };
    n == 8 || std::io::Error::last_os_error().raw_os_error() == Some(libc::ECANCELED)
}

/// inotify, for config edits and (in tests) a fixture power supply.
struct Inotify {
    fd: OwnedFd,
}

impl Inotify {
    fn open() -> Option<Self> {
        // SAFETY: plain syscall; the result is checked.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        // SAFETY: a new descriptor nothing else owns.
        (fd >= 0).then(|| Inotify {
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }

    fn watch(&self, path: &Path, mask: u32) -> Option<i32> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: a valid descriptor and NUL-terminated path.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
        (wd >= 0).then_some(wd)
    }

    /// The watch descriptors that had events (names are not needed).
    fn drain(&self) -> Vec<i32> {
        let mut wds = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: reading into a local buffer.
            let n = unsafe {
                libc::read(
                    self.fd.as_raw_fd(),
                    buf.as_mut_ptr() as *mut libc::c_void,
                    buf.len(),
                )
            };
            if n <= 0 {
                return wds;
            }
            let mut at = 0usize;
            let header = std::mem::size_of::<libc::inotify_event>();
            while at + header <= n as usize {
                // SAFETY: the kernel wrote whole events; read_unaligned copes
                // with the byte buffer's alignment.
                let ev: libc::inotify_event = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(at) as *const libc::inotify_event)
                };
                if !wds.contains(&ev.wd) {
                    wds.push(ev.wd);
                }
                at += header + ev.len as usize;
            }
        }
    }
}

const CONFIG_MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_MOVED_TO
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM;

/// Kernel uevents: which subsystems spoke.
fn drain_uevents(u: &DrmUevents) -> (bool, bool) {
    let (mut drm, mut power) = (false, false);
    let mut buffer = [0u8; 8192];
    loop {
        // SAFETY: reading into a local buffer from a nonblocking socket.
        let read = unsafe {
            libc::recv(
                u.fd,
                buffer.as_mut_ptr() as *mut libc::c_void,
                buffer.len(),
                0,
            )
        };
        if read < 0 {
            // ENOBUFS: messages were lost; look at everything again.
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS) {
                drm = true;
                power = true;
                continue;
            }
            return (drm, power);
        }
        if read == 0 {
            return (drm, power);
        }
        let message = nirux_ipc::uevent::properties(&buffer[..read as usize]);
        drm |= drm_uevent_is_hotplug(message);
        power |= power_uevent(message);
    }
}

// ── Notices: NIRUX says what it changed by itself ──────────────────────────

/// One automatic change, said on screen: what changed, what it means, and
/// where to change it (a NIRUSETTINGS setting id, `component:key`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub summary: String,
    pub detail: String,
    pub how: &'static str,
    pub setting: &'static str,
}

/// The setting ids the notices open (`nirusettings --show ID`).
pub(crate) const FRUGAL_SETTING: &str = "niruwm:battery.frugal";
pub(crate) const POWER_SETTING: &str = "niruwm:battery.auto_profile";
pub(crate) const NIGHTLIGHT_SETTING: &str = "niruwm:nightlight.mode";
const BATTERY_HOW: &str = "Change it in Settings: Window manager, Battery and power.";
const NIGHTLIGHT_HOW: &str =
    "Change it in Settings: Window manager, Night light; Super+N switches it for now.";

static NOTICES: std::sync::Mutex<Vec<Notice>> = std::sync::Mutex::new(Vec::new());

fn notice(n: Notice) {
    if let Ok(mut q) = NOTICES.lock() {
        q.push(n);
    }
}

/// The notices of one wake as one notification: a change of power source
/// turns on frugal mode and changes the power profile at once, and that is
/// one message, not two. (summary, body, setting id)
pub(crate) fn combine(notices: &[Notice]) -> Option<(String, String, &'static str)> {
    let first = notices.first()?;
    let summary = notices
        .iter()
        .map(|n| n.summary.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let mut body: Vec<String> = notices
        .iter()
        .map(|n| n.detail.clone())
        .filter(|d| !d.is_empty())
        .collect();
    let mut hows: Vec<&str> = Vec::new();
    for n in notices {
        if !hows.contains(&n.how) {
            hows.push(n.how);
        }
    }
    body.extend(hows.iter().map(|h| h.to_string()));
    Some((summary, body.join("\n"), first.setting))
}

/// Send what this wake changed, unless `[notices] auto_changes` is off. The
/// notification goes through `notify-send` on a thread of its own, so the
/// daemon never waits for the notification service.
fn flush_notices() {
    let pending = match NOTICES.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => return,
    };
    if pending.is_empty() {
        return;
    }
    let on = Config::load()
        .map(|c| c.notices.auto_changes)
        .unwrap_or(true);
    let Some((summary, body, setting)) = combine(&pending) else {
        return;
    };
    log(format!(
        "notice{}: {summary}",
        if on {
            ""
        } else {
            " (not shown: [notices] auto_changes = false)"
        }
    ));
    if !on || std::env::var_os("NIRUCTL_NO_NOTICES").is_some() {
        return;
    }
    let Some(send) = program("notify-send") else {
        return;
    };
    let args = notice_args(&summary, &body, setting);
    std::thread::spawn(move || {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_bounded(&send, &refs, Duration::from_secs(5));
    });
}

/// `notify-send` arguments for a notice: app NIRUX, category
/// `x-nirux.auto`, low urgency, six seconds, and the `x-nirux-open` hint
/// NIRUNOTIFY turns into a **Settings…** action.
pub(crate) fn notice_args(summary: &str, body: &str, setting: &str) -> Vec<String> {
    vec![
        "-a".into(),
        "NIRUX".into(),
        "-c".into(),
        "x-nirux.auto".into(),
        "-u".into(),
        "low".into(),
        "-t".into(),
        "6000".into(),
        "-h".into(),
        format!("string:x-nirux-open:nirusettings --show {setting}"),
        summary.into(),
        body.into(),
    ]
}

// ── What happened since the last wake ──────────────────────────────────────

#[derive(Default)]
struct Wake {
    randr: bool,
    drm: bool,
    power_source: bool,
    route: bool,
    config: bool,
    studio: bool,
    /// `niructl studio` changed studio mode (see [`studio_nudge`]).
    studio_nudge: bool,
    nightlight_timer: bool,
    resumed: bool,
}

// ── Night light ────────────────────────────────────────────────────────────

struct Nightlight {
    light: NightLight,
    /// Whether the schedule had the evening on at the last look (fixed and
    /// gradual modes), to say when it starts and ends by itself.
    night: Option<bool>,
    stamp: Option<(SystemTime, u64)>,
    next: Option<SystemTime>,
    _lock: fs::File,
}

impl Nightlight {
    fn start() -> Started<Self> {
        if !which("gammastep") {
            log("night light: gammastep is not installed; not watching");
            return Ok(None);
        }
        let Some(lock) = part_lock("nightlight-watch").map_err(|e| e.to_string())? else {
            return Err(StartError::Busy(
                "a night-light watcher already runs for this display".into(),
            ));
        };
        let light = NightLight::new(&nightlight_initial_config());
        eprintln!("niructl: nightlight: watching, mode {}", light.nl.mode);
        let mut n = Nightlight {
            light,
            night: None,
            stamp: nightlight_config_stamp(),
            next: None,
            _lock: lock,
        };
        n.reconcile();
        Ok(Some(n))
    }

    fn reconcile(&mut self) {
        if self.light.nl.mode != "manual" {
            if let Err(e) = self.light.reconcile() {
                eprintln!("niructl: nightlight: {e}");
            }
        }
        self.next = self.light.next_change().map(|d| SystemTime::now() + d);
        let night = self
            .light
            .scheduled_at(nightlight_now())
            .map(|(_, night)| night);
        if let (Some(was), Some(now)) = (self.night, night) {
            if was != now {
                notice(nightlight_notice(&self.light.nl, now));
            }
        }
        self.night = night;
    }

    fn wake(&mut self, w: &Wake) {
        if w.config {
            let now_stamp = nightlight_config_stamp();
            if now_stamp != self.stamp {
                self.stamp = now_stamp;
                match Config::load() {
                    Ok(c) => {
                        let next = NightLight::new(&c);
                        if next.nl.mode != self.light.nl.mode {
                            eprintln!(
                                "niructl: nightlight: mode {} -> {}",
                                self.light.nl.mode, next.nl.mode
                            );
                        }
                        self.light = next;
                        self.reconcile();
                        return;
                    }
                    Err(e) => eprintln!(
                        "niructl: nightlight: config has an error, keeping the last good settings: {e}"
                    ),
                }
            }
        }
        let due = self.next.is_some_and(|at| SystemTime::now() >= at);
        if w.nightlight_timer || due || w.resumed {
            self.reconcile();
        }
    }

    fn status(&self) -> String {
        format!("watching, mode {}", self.light.nl.mode)
    }
}

/// What the night light's evening or morning says.
pub(crate) fn nightlight_notice(nl: &crate::config::NightlightConfig, night: bool) -> Notice {
    let (summary, detail) = match (nl.mode.as_str(), night) {
        ("gradual", true) => (
            "Night light: evening".to_string(),
            format!(
                "The screen warms slowly towards {} K by {}.",
                nl.temperature, nl.deepest_at
            ),
        ),
        (_, true) => (
            "Night light on".to_string(),
            format!("{} K until {}.", nl.temperature, nl.off),
        ),
        (_, false) => ("Night light off for the day".to_string(), String::new()),
    };
    Notice {
        summary,
        detail,
        how: NIGHTLIGHT_HOW,
        setting: NIGHTLIGHT_SETTING,
    }
}

impl NightLight {
    /// What the schedule wants at local time `t`: (kelvin, night). None for
    /// modes without a computable schedule (manual, solar).
    fn scheduled_at(&self, t: chrono::NaiveDateTime) -> Option<(Option<u32>, bool)> {
        let nl = &self.nl;
        match nl.mode.as_str() {
            "fixed" => {
                let on = clock_minutes(&nl.on)?;
                let off = clock_minutes(&nl.off)?;
                let now = t.hour() * 60 + t.minute();
                let night = fixed_schedule_active(now, on, off);
                Some((night.then_some(nl.temperature), night))
            }
            "gradual" => {
                let (lat, lon) = (self.latitude, self.longitude);
                let p = nightlight::position(&self.gradual(), t, |date| {
                    nightlight::sun_times(lat, lon, date)
                });
                Some((Some(p.kelvin.unwrap_or(nl.day_temperature)), p.night()))
            }
            _ => None,
        }
    }

    /// How long until the schedule wants something else. Manual mode never
    /// changes; solar asks gammastep, so it keeps the 30 s step. During a
    /// glide the step is 30 s as before 0.40; otherwise the watcher sleeps
    /// until the minute before the next change.
    fn next_change(&self) -> Option<Duration> {
        match self.nl.mode.as_str() {
            "manual" => return None,
            "fixed" | "gradual" => {}
            _ => return Some(NIGHTLIGHT_STEP),
        }
        let now = nightlight_now();
        let Some(first) = self.scheduled_at(now) else {
            return Some(NIGHTLIGHT_STEP);
        };
        let max_minutes = NIGHTLIGHT_MAX_SLEEP.as_secs() / 60;
        for minute in 1..=max_minutes {
            let t = now + chrono::Duration::minutes(minute as i64);
            if self.scheduled_at(t) != Some(first) {
                let before = Duration::from_secs((minute - 1) * 60);
                return Some(before.max(NIGHTLIGHT_STEP));
            }
        }
        Some(NIGHTLIGHT_MAX_SLEEP)
    }
}

// ── Power source, power profile ────────────────────────────────────────────

struct Power {
    cfg: crate::config::BatteryConfig,
    auto: PowerAuto,
    studio: bool,
    pending: bool,
    _lock: fs::File,
}

impl Power {
    /// The checks `niructl powerprofile watch` always made; None (with the
    /// same message) when there is nothing to watch.
    fn start(studio: bool, source: &str) -> Started<Self> {
        let cfg = Config::load().map(|c| c.battery).unwrap_or_default();
        if !cfg.auto_profile {
            println!("automatic power profile is off ([battery] auto_profile)");
            return Ok(None);
        }
        if program("powerprofilesctl").is_none() {
            println!("powerprofilesctl (power-profiles-daemon) is not installed; nothing to watch");
            return Ok(None);
        }
        if source == "unknown" {
            println!("no system battery; nothing to watch");
            return Ok(None);
        }
        let Some(lock) = part_lock("power-watch").map_err(|e| e.to_string())? else {
            return Err(StartError::Busy(
                "a power profile watcher already runs for this display".into(),
            ));
        };
        let mut auto = power_auto_read();
        auto.hold = false;
        match power_auto_apply(&cfg, source, studio, &mut auto) {
            Ok(line) => println!("{line}"),
            Err(e) => eprintln!("niructl powerprofile watch: {e}"),
        }
        let _ = power_auto_write(&auto);
        Ok(Some(Power {
            cfg,
            auto,
            studio,
            pending: studio,
            _lock: lock,
        }))
    }

    /// The settings changed: read `[battery]` again and look at once (the
    /// low-battery threshold may have moved).
    fn config_changed(&mut self, now: &str, studio_now: bool) {
        if let Ok(c) = Config::load() {
            self.cfg = c.battery;
        }
        self.look(now, studio_now);
    }

    /// One look, as the old loop made every 5 seconds. Besides a plug or
    /// unplug, on battery the charge crossing `[battery]
    /// power_saver_below_percent` (0.53) changes the profile.
    fn look(&mut self, now: &str, studio_now: bool) {
        let last = self.auto.source.clone();
        let mut apply =
            power_step(&last, now, self.studio, studio_now, &mut self.pending) == PowerStep::Apply;
        if !apply && now == last && now == "battery" {
            let file = power_auto_read();
            let low = power_auto_low(&self.cfg, now, self.auto.low);
            if self.auto.low != Some(low) {
                self.auto.hold = file.hold;
                apply =
                    power_level_step(self.auto.low, low, file.hold, studio_now, &mut self.pending)
                        == PowerStep::Apply;
                if !apply {
                    self.auto.low = Some(low);
                    let _ = power_auto_write(&self.auto);
                }
            }
        }
        if apply {
            let cfg = Config::load()
                .map(|c| c.battery)
                .unwrap_or(self.cfg.clone());
            let mut next = power_auto_read();
            next.hold = false;
            if now == last && next.low.is_none() {
                next.low = self.auto.low;
            }
            match power_auto_apply(&cfg, now, studio_now, &mut next) {
                Ok(line) => {
                    println!("{line}");
                    let low = next.low == Some(true);
                    if let Some(n) = power_notice(&cfg, now, low, studio_now, &line) {
                        notice(n);
                    }
                }
                Err(e) => eprintln!("niructl powerprofile watch: {e}"),
            }
            self.cfg = cfg;
            self.auto = next;
            let _ = power_auto_write(&self.auto);
        } else if now != last {
            // Studio mode holds it: remember the source, apply later.
            self.auto.source = now.to_string();
            self.auto.hold = false;
            let _ = power_auto_write(&self.auto);
        }
        self.studio = studio_now;
    }

    fn status(&self) -> String {
        format!(
            "on {}{}",
            self.auto.source,
            if self.pending {
                ", waiting for studio mode to end"
            } else {
                ""
            }
        )
    }
}

/// What a power profile the source chose says (None when it left the
/// profile alone or studio mode holds it).
pub(crate) fn power_notice(
    cfg: &crate::config::BatteryConfig,
    source: &str,
    low_battery: bool,
    studio: bool,
    line: &str,
) -> Option<Notice> {
    let target = cfg.profile_for(source, low_battery)?;
    if studio || !line.ends_with(&format!("power profile {target}")) {
        return None;
    }
    let low = source == "battery"
        && low_battery
        && cfg.profile_on_battery.trim() == "power-saver"
        && cfg.power_saver_below_percent < 100;
    Some(Notice {
        summary: if low {
            format!(
                "Power profile {target}: battery below {} %",
                cfg.power_saver_below_percent
            )
        } else {
            format!("Power profile {target}: on {}", source_name(source))
        },
        detail: if low {
            "The battery is low: power-saver keeps it going longer.".into()
        } else {
            "The power profile follows the power source.".into()
        },
        how: BATTERY_HOW,
        setting: POWER_SETTING,
    })
}

/// "battery" or "AC", as people say it.
fn source_name(source: &str) -> &str {
    match source {
        "ac" => "AC",
        other => other,
    }
}

// ── Frugal mode ────────────────────────────────────────────────────────────

/// Root property: "1" while frugal mode is on.
pub(crate) const FRUGAL_PROPERTY: &str = nirux_ipc::prop::FRUGAL.name;
/// Root property: the compositor command line frugal mode stopped (NUL
/// separated), so it can be started again on AC. On the root window it ends
/// with the X server, so a stale value can never leak into a new session.
const FRUGAL_PICOM: &str = "_NIRUX_FRUGAL_PICOM";

/// Whether frugal mode is wanted for this source and setting.
pub(crate) fn frugal_wanted(enabled: bool, source: &str) -> bool {
    enabled && source == "battery"
}

struct Frugal {
    enabled: bool,
    /// `[battery] frugal_compositor`: frugal mode stops the compositor.
    compositor: bool,
    active: bool,
    /// A compositor to start again once studio mode lets go.
    restore_waiting: bool,
}

fn root_text(c: &RustConnection, root: Window, name: &str) -> Option<Vec<u8>> {
    let atom = atom_named(c, name).ok()?;
    let reply = c
        .get_property(false, root, atom, AtomEnum::ANY, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    (reply.type_ != u32::from(AtomEnum::NONE)).then_some(reply.value)
}

fn set_root_text(c: &RustConnection, root: Window, name: &str, value: Option<&[u8]>) {
    let Ok(atom) = atom_named(c, name) else {
        return;
    };
    let _ = match value {
        Some(v) => c
            .change_property(
                PropMode::REPLACE,
                root,
                atom,
                AtomEnum::STRING,
                8,
                v.len() as u32,
                v,
            )
            .map(|_| ()),
        None => c.delete_property(root, atom).map(|_| ()),
    };
    let _ = c.flush();
}

/// Whether the screensaver and the lock screen have their own battery saver
/// on (`battery_saver = true` in `~/.config/niruui/screensaver.toml` and
/// `lock.toml`): only then do they turn still in frugal mode.
fn battery_savers() -> (bool, bool) {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("niruui");
    let on = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| t.get("battery_saver").and_then(toml::Value::as_bool))
            .unwrap_or(false)
    };
    (on("screensaver.toml"), on("lock.toml"))
}

/// What frugal mode does, said truthfully: the bar always, the screensaver
/// and lock only with their own battery saver, the compositor as
/// `compositor` says ("" when there is nothing to say about it).
pub(crate) fn frugal_effects(savers: (bool, bool), compositor: &str) -> String {
    let mut parts = vec!["the bar's title stops scrolling".to_string()];
    match savers {
        (true, true) => parts.push("the screensaver and lock screen are still".into()),
        (true, false) => {
            parts.push("the screensaver is still (the lock screen keeps its look)".into())
        }
        (false, true) => {
            parts.push("the lock screen is still (the screensaver keeps its look)".into())
        }
        (false, false) => parts.push("the screensaver and lock screen keep their look".into()),
    }
    if !compositor.is_empty() {
        parts.push(compositor.to_string());
    }
    parts.join(", ")
}

impl Frugal {
    fn start(x: Option<&X>) -> Option<Self> {
        let x = x?;
        let battery = Config::load().map(|c| c.battery).unwrap_or_default();
        let active = root_text(&x.c, x.root, FRUGAL_PROPERTY).is_some_and(|v| v == b"1");
        Some(Frugal {
            enabled: battery.frugal,
            compositor: battery.frugal_compositor,
            active,
            restore_waiting: root_text(&x.c, x.root, FRUGAL_PICOM).is_some(),
        })
    }

    fn look(&mut self, x: &X, source: &str, studio: bool, config: bool) {
        if config {
            let battery =
                Config::load()
                    .map(|c| c.battery)
                    .unwrap_or(crate::config::BatteryConfig {
                        frugal: self.enabled,
                        frugal_compositor: self.compositor,
                        ..crate::config::BatteryConfig::default()
                    });
            if battery.frugal != self.enabled {
                log(format!(
                    "frugal mode {} ([battery] frugal)",
                    if battery.frugal {
                        "allowed"
                    } else {
                        "switched off"
                    }
                ));
            }
            self.enabled = battery.frugal;
            if battery.frugal_compositor != self.compositor {
                self.compositor = battery.frugal_compositor;
                log(format!(
                    "frugal mode {} the compositor ([battery] frugal_compositor)",
                    if self.compositor { "stops" } else { "keeps" }
                ));
                if self.active && frugal_wanted(self.enabled, source) {
                    if self.compositor {
                        if let Some(what) = self.stop_compositor(x) {
                            log(format!("frugal mode: {what}"));
                        }
                    } else {
                        self.restore(x, studio);
                    }
                }
            }
        }
        let wanted = frugal_wanted(self.enabled, source);
        if wanted && !self.active {
            self.enter(x);
        } else if !wanted && self.active {
            self.leave(x, studio);
        } else if !wanted && self.restore_waiting {
            self.restore(x, studio);
        }
    }

    /// Stop the session's compositor and remember its command line. `None`
    /// when none runs.
    fn stop_compositor(&mut self, x: &X) -> Option<&'static str> {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let running = studio::session_picoms(&display);
        let (_, argv) = running.first()?;
        if root_text(&x.c, x.root, FRUGAL_PICOM).is_none() {
            set_root_text(&x.c, x.root, FRUGAL_PICOM, Some(argv.join("\0").as_bytes()));
        }
        let pids: Vec<u32> = running.iter().map(|(p, _)| *p).collect();
        self.restore_waiting = true;
        Some(if studio::stop_picoms(&pids) {
            "compositor stopped"
        } else {
            "the compositor did not stop"
        })
    }

    fn enter(&mut self, x: &X) {
        self.active = true;
        set_root_text(&x.c, x.root, FRUGAL_PROPERTY, Some(b"1"));
        let compositor = if self.compositor {
            self.stop_compositor(x).unwrap_or("")
        } else {
            "compositor kept ([battery] frugal_compositor = false)"
        };
        let what = frugal_effects(battery_savers(), compositor);
        log(format!("on battery: frugal mode on ({what})"));
        notice(Notice {
            summary: "Frugal mode on: on battery".into(),
            detail: format!("{}.", capitalise(&what)),
            how: BATTERY_HOW,
            setting: FRUGAL_SETTING,
        });
    }

    fn leave(&mut self, x: &X, studio: bool) {
        self.active = false;
        set_root_text(&x.c, x.root, FRUGAL_PROPERTY, None);
        log("frugal mode off");
        let back = match (
            root_text(&x.c, x.root, FRUGAL_PICOM).is_some(),
            battery_savers(),
        ) {
            (true, (false, false)) => "The bar's title scroll and the compositor are back.",
            (true, _) => {
                "The bar's title scroll, the animated screensaver and lock and the compositor are back."
            }
            (false, (false, false)) => "The bar's title scroll is back.",
            (false, _) => "The bar's title scroll and the animated screensaver and lock are back.",
        };
        notice(Notice {
            summary: "Frugal mode off: on AC".into(),
            detail: back.into(),
            how: BATTERY_HOW,
            setting: FRUGAL_SETTING,
        });
        self.restore(x, studio);
    }

    /// Start the compositor frugal mode stopped, unless studio mode holds
    /// it off (then when it ends) or one runs again already.
    fn restore(&mut self, x: &X, studio: bool) {
        let Some(saved) = root_text(&x.c, x.root, FRUGAL_PICOM) else {
            self.restore_waiting = false;
            return;
        };
        if studio {
            self.restore_waiting = true;
            return;
        }
        self.restore_waiting = false;
        set_root_text(&x.c, x.root, FRUGAL_PICOM, None);
        let display = std::env::var("DISPLAY").unwrap_or_default();
        if !studio::session_picoms(&display).is_empty() {
            log("compositor already running again; left as it is");
            return;
        }
        let argv: Vec<String> = saved
            .split(|b| *b == 0)
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .filter(|a| !a.is_empty())
            .collect();
        if argv.is_empty() {
            return;
        }
        match studio::start_picom(&argv, &display) {
            Ok(()) => log("compositor started again"),
            Err(e) => log(format!("compositor: {e}")),
        }
    }

    fn status(&self, source: &str) -> String {
        frugal_line(self.enabled, self.compositor, self.active, source)
    }
}

fn capitalise(text: &str) -> String {
    let mut c = text.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The one line `niructl frugal` and `niructl session status` print.
pub(crate) fn frugal_line(enabled: bool, compositor: bool, active: bool, source: &str) -> String {
    if source == "unknown" {
        return "off (no system battery)".into();
    }
    if !enabled {
        return "off ([battery] frugal = false)".into();
    }
    if active {
        let c = if compositor {
            "the compositor is off"
        } else {
            "the compositor stays on"
        };
        format!("on (on battery: {})", frugal_effects(battery_savers(), c))
    } else {
        format!("off (on {source}; on battery it turns on)")
    }
}

// ── Studio mode: the charger and xruns ─────────────────────────────────────

/// What a notice from studio mode opens (`nirusettings --show ID`).
const STUDIO_SETTING: &str = "niruwm:studio.auto_enable";
const STUDIO_HOW: &str = "Change it in Settings: Window manager, Studio.";
/// pw-top ended while studio mode is on: start it again after this long.
const XRUN_RESTART: Duration = Duration::from_secs(30);
/// 0.58.1: while studio mode is on, look this often whether PipeWire was
/// started again (its process changed): it forgets the forced buffer.
const PW_LOOK: Duration = Duration::from_secs(3);

/// A folder `niructl studio` touches after every change, so the daemon
/// hears of studio mode without root property events (a wake-up on every
/// focus change).
fn studio_nudge_dir() -> PathBuf {
    runtime_dir().join(format!("studio-{}", display_key()))
}

/// Tell the session daemon of this display that studio mode changed. Only
/// where a daemon made the folder; nothing otherwise.
pub(crate) fn studio_nudge() {
    let dir = studio_nudge_dir();
    if dir.is_dir() {
        let _ = fs::write(dir.join("changed"), b"1\n");
    }
}

/// One `pw-top -b` and what it printed but was not a whole line yet.
struct XrunReader {
    child: std::process::Child,
    out: std::process::ChildStdout,
    partial: Vec<u8>,
}

struct StudioWatch {
    cfg: crate::config::StudioConfig,
    on: bool,
    reader: Option<XrunReader>,
    counter: studio::XrunCounter,
    restart_at: Option<Instant>,
    said_missing: bool,
    nudge_wd: Option<i32>,
    /// 0.58.1: PipeWire's process when last looked (None: not running),
    /// the next look, and a forced value still to put back.
    pw_pid: Option<u32>,
    pw_look_at: Option<Instant>,
    pw_again: bool,
    /// 0.60: the shield's memory between sweeps (studio mode on).
    shield: crate::shield::Cache,
    _lock: fs::File,
}

impl StudioWatch {
    fn start(x: Option<&X>, ino: Option<&Inotify>) -> Started<Self> {
        let Some(x) = x else {
            return Ok(None);
        };
        let Some(lock) = part_lock("studio-watch").map_err(|e| e.to_string())? else {
            return Err(StartError::Busy(
                "a studio watcher already runs for this display".into(),
            ));
        };
        let dir = studio_nudge_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut w = StudioWatch {
            cfg: Config::load().map(|c| c.studio).unwrap_or_default(),
            on: false,
            reader: None,
            counter: studio::XrunCounter::default(),
            restart_at: None,
            said_missing: false,
            nudge_wd: ino.and_then(|i| i.watch(&dir, CONFIG_MASK)),
            pw_pid: None,
            pw_look_at: None,
            pw_again: false,
            shield: crate::shield::Cache::default(),
            _lock: lock,
        };
        // Studio mode may be on already (the daemon started again); a
        // warning left from a session daemon that ended goes when it is off.
        w.look(x);
        if !w.on {
            set_root_text(&x.c, x.root, studio::XRUNS_PROP, None);
            // 0.60: a shield left by a session daemon or niructl that
            // ended while studio mode was on (a crash) is put back.
            for l in studio::shield_restore(&display_name()) {
                log(format!("studio: left from before: {l}"));
            }
            for l in studio::cpu_restore(&display_name()) {
                log(format!("studio: left from before: {l}"));
            }
        }
        Ok(Some(w))
    }

    /// Studio mode may have changed: start or stop the xrun watch. Also
    /// after `niructl studio xruns dismiss`, which removes the warning.
    fn look(&mut self, x: &X) {
        let on = x.studio_on();
        if on == self.on {
            if on && root_text(&x.c, x.root, studio::XRUNS_PROP).is_none() {
                // Dismissed (or never shown): only new xruns count.
                self.counter.forget();
            }
            return;
        }
        self.on = on;
        if on {
            self.cfg = Config::load().map(|c| c.studio).unwrap_or_default();
            self.counter = studio::XrunCounter::default();
            self.start_xruns();
            self.pw_pid =
                studio::pipewire_pid(std::path::Path::new("/proc"), unsafe { libc::getuid() });
            self.pw_again = false;
            self.pw_look_at = Some(Instant::now() + PW_LOOK);
            self.shield = crate::shield::Cache::default();
            self.shield_sweep();
        } else {
            self.stop_xruns();
            self.restart_at = None;
            self.pw_look_at = None;
            self.pw_again = false;
            // 0.60: `niructl studio off` put the shield back already;
            // this covers a switch turned off any other way.
            for l in studio::shield_restore(&display_name()) {
                log(format!("studio: {l}"));
            }
            for l in studio::cpu_restore(&display_name()) {
                log(format!("studio: {l}"));
            }
            // The warning is about this studio session only.
            set_root_text(&x.c, x.root, studio::XRUNS_PROP, None);
        }
    }

    /// 0.60: lower the desktop programs started since the last sweep.
    fn shield_sweep(&mut self) {
        if !self.on || !self.cfg.shield {
            return;
        }
        let env = crate::shield::Env::system(&display_name());
        let Some(_g) = crate::shield::lock(&env) else {
            return;
        };
        let pol = crate::shield::Policy::new(&env, &self.cfg.shield_cpus, &self.cfg.shield_exempt);
        let s = crate::shield::sweep(&env, &pol, &mut crate::shield::Real, &mut self.shield);
        if s.new > 0 || s.given_back > 0 {
            log(format!(
                "studio: shield: {} desktop programs lowered ({} new), {} audio programs given their own values back",
                s.shielded, s.new, s.given_back
            ));
        }
    }

    fn config_changed(&mut self) {
        if let Ok(c) = Config::load() {
            let watch = c.studio.xrun_watch;
            if self.on && self.cfg.shield && !c.studio.shield {
                for l in studio::shield_restore(&display_name()) {
                    log(format!("studio: shield turned off: {l}"));
                }
            }
            if self.on && self.cfg.cpu_performance && !c.studio.cpu_performance {
                for l in studio::cpu_restore(&display_name()) {
                    log(format!("studio: cpu_performance turned off: {l}"));
                }
            } else if self.on && !self.cfg.cpu_performance && c.studio.cpu_performance {
                for l in studio::cpu_apply(&display_name()) {
                    log(format!("studio: cpu_performance turned on: {l}"));
                }
            }
            let shield_on = self.on && !self.cfg.shield && c.studio.shield;
            self.cfg = c.studio;
            if shield_on {
                self.shield = crate::shield::Cache::default();
                self.shield_sweep();
            }
            if self.on && !watch {
                self.stop_xruns();
                self.restart_at = None;
            } else if self.on && watch && self.reader.is_none() && self.restart_at.is_none() {
                self.start_xruns();
            }
        }
    }

    /// The power source changed: studio mode waiting for the charger takes
    /// the AC profile now.
    fn plugged(&mut self, x: &X) {
        if !self.on {
            return;
        }
        let s = studio::Session {
            c: &x.c,
            root: x.root,
            display: std::env::var("DISPLAY").unwrap_or_default(),
        };
        match studio::plugged_in(&s, &self.cfg, &mut StudioEffects) {
            Ok(Some(line)) => {
                log(format!("studio: charger plugged in: {line}"));
                if self.cfg.cpu_performance {
                    for l in studio::cpu_apply(&s.display) {
                        log(format!("studio: charger plugged in: {l}"));
                    }
                }
                notice(Notice {
                    summary: format!("Studio mode: {line}"),
                    detail: "The charger is plugged in.".into(),
                    how: STUDIO_HOW,
                    setting: STUDIO_SETTING,
                });
            }
            Ok(None) => {}
            Err(e) => log(format!("studio: {e}")),
        }
    }

    fn start_xruns(&mut self) {
        use std::os::unix::process::CommandExt;
        if !self.cfg.xrun_watch || self.reader.is_some() {
            return;
        }
        let Some(pw_top) = program("pw-top") else {
            if !self.said_missing {
                log("studio: pw-top (PipeWire) is not installed; no xrun watch");
                self.said_missing = true;
            }
            return;
        };
        let mut command = std::process::Command::new(pw_top);
        command
            .arg("-b")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        // SAFETY: prctl in the child before exec; it ends with the daemon.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        match command.spawn() {
            Ok(mut child) => {
                let Some(out) = child.stdout.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                };
                // SAFETY: fcntl on a descriptor this process owns.
                unsafe {
                    let fd = out.as_raw_fd();
                    let flags = libc::fcntl(fd, libc::F_GETFL);
                    libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
                log("studio: watching PipeWire for xruns (pw-top -b)");
                self.reader = Some(XrunReader {
                    child,
                    out,
                    partial: Vec::new(),
                });
            }
            Err(e) => {
                log(format!("studio: cannot start pw-top: {e}"));
                self.restart_at = Some(Instant::now() + XRUN_RESTART);
            }
        }
    }

    fn stop_xruns(&mut self) {
        if let Some(mut r) = self.reader.take() {
            let _ = r.child.kill();
            let _ = r.child.wait();
            log(format!(
                "studio: xrun watch ended ({} xruns while it ran)",
                self.counter.total
            ));
        }
    }

    fn fd(&self) -> Option<RawFd> {
        self.reader.as_ref().map(|r| r.out.as_raw_fd())
    }

    /// Read what pw-top printed; the bar's warning when xruns repeat.
    fn read(&mut self, x: Option<&X>) {
        use std::io::Read;
        let Some(r) = self.reader.as_mut() else {
            return;
        };
        let mut ended = false;
        let mut buf = [0u8; 8192];
        loop {
            match r.out.read(&mut buf) {
                Ok(0) => {
                    ended = true;
                    break;
                }
                Ok(n) => {
                    r.partial.extend_from_slice(&buf[..n]);
                    // A line longer than this is not pw-top's.
                    if r.partial.len() > 1 << 20 {
                        r.partial.clear();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    ended = true;
                    break;
                }
            }
        }
        let mut due = None;
        while let Some(at) = r.partial.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = r.partial.drain(..=at).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(found) = self
                .counter
                .line(line.trim_end(), Instant::now(), &self.cfg)
            {
                due = Some(found);
            }
        }
        if let (Some((count, row)), Some(x)) = (due, x) {
            let profile = power_profile_state().ok().map(|state| state.active);
            let n = studio::xrun_notice(count, &self.cfg, &row, profile.as_deref());
            // One warning on the root for NIRUBAR's `xruns` module, written
            // only when its text changes; a later burst updates it.
            let text = n.text();
            if root_text(&x.c, x.root, studio::XRUNS_PROP).as_deref() != Some(text.as_bytes()) {
                log(format!("studio: {}", n.summary));
                set_root_text(&x.c, x.root, studio::XRUNS_PROP, Some(text.as_bytes()));
            }
        }
        if ended {
            self.stop_xruns();
            if self.on {
                log("studio: pw-top ended; trying again in 30 s");
                self.restart_at = Some(Instant::now() + XRUN_RESTART);
            }
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match (self.restart_at, self.pw_look_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn tick(&mut self, now: Instant, x: Option<&X>) {
        if self.restart_at.is_some_and(|at| now >= at) {
            self.restart_at = None;
            if self.on {
                self.start_xruns();
            }
        }
        if self.pw_look_at.is_some_and(|at| now >= at) {
            self.pw_look_at = self.on.then(|| now + PW_LOOK);
            if self.on {
                self.look_pipewire(x);
                self.look_holder(x);
                self.shield_sweep();
            }
        }
    }

    /// 0.59.1: the program holding studio mode's buffer is gone (NIRUDAW
    /// killed before it let go): studio mode's own size comes back.
    fn look_holder(&mut self, x: Option<&X>) {
        let Some(x) = x else { return };
        let s = studio::Session {
            c: &x.c,
            root: x.root,
            display: std::env::var("DISPLAY").unwrap_or_default(),
        };
        match studio::holder_left(&s, &self.cfg, &mut StudioEffects) {
            Ok(Some(line)) => log(format!("studio: {line}")),
            Ok(None) => {}
            Err(e) => log(format!("studio: the buffer holder is gone: {e}")),
        }
    }

    /// 0.58.1: PipeWire started again while studio mode is on (it forgets
    /// `clock.force-quantum`): force studio mode's buffer and rate again,
    /// and start the xrun watch again at once (its pw-top ended with the
    /// old PipeWire).
    fn look_pipewire(&mut self, x: Option<&X>) {
        let pid = studio::pipewire_pid(std::path::Path::new("/proc"), unsafe { libc::getuid() });
        if pid != self.pw_pid {
            if let (Some(_), Some(new)) = (self.pw_pid, pid) {
                log(format!("studio: PipeWire started again (process {new})"));
            }
            if pid.is_some() {
                self.pw_again = true;
            }
            self.pw_pid = pid;
        }
        let Some(x) = x.filter(|_| self.pw_again && pid.is_some()) else {
            return;
        };
        let s = studio::Session {
            c: &x.c,
            root: x.root,
            display: std::env::var("DISPLAY").unwrap_or_default(),
        };
        match studio::pipewire_restarted(&s, &mut StudioEffects) {
            Ok(lines) => {
                self.pw_again = false;
                for l in lines {
                    log(format!("studio: {l}"));
                }
                if self.reader.is_none() && self.cfg.xrun_watch {
                    self.restart_at = None;
                    // The new PipeWire's quantum settles first.
                    self.counter = studio::XrunCounter::default();
                    self.start_xruns();
                }
            }
            // Not answering yet: the next look tries again.
            Err(e) => log(format!("studio: PipeWire started again, not ready: {e}")),
        }
    }

    fn status(&self) -> String {
        if !self.on {
            return "studio mode off".into();
        }
        let shield = if self.cfg.shield {
            crate::shield::describe(&crate::shield::Env::system(&display_name()))
                .first()
                .map(|l| format!("; {l}"))
                .unwrap_or_default()
        } else {
            "; shield off ([studio] shield)".into()
        };
        format!("{}{shield}", self.status_xruns())
    }

    fn status_xruns(&self) -> String {
        if self.reader.is_some() {
            format!(
                "studio mode on; watching xruns ({} since it turned on, {} left out while the quantum settled)",
                self.counter.total, self.counter.settled
            )
        } else if !self.cfg.xrun_watch {
            "studio mode on; xrun watch off ([studio] xrun_watch)".into()
        } else if self.restart_at.is_some() {
            "studio mode on; pw-top ended, starting it again soon".into()
        } else {
            "studio mode on; no pw-top, no xrun watch".into()
        }
    }
}

// ── Sleep lock (logind delay inhibitor) ────────────────────────────────────

struct SleepLock {
    bus: Option<nirudbus::Connection>,
    inhibitor: Option<OwnedFd>,
    retry_at: Option<Instant>,
    backoff: Duration,
    said_unavailable: bool,
    locking: Option<std::thread::JoinHandle<()>>,
    /// Asking logind again for the inhibitor on the same connection, while
    /// it still says the sleep is in progress (see `take_inhibitor`).
    retake_at: Option<Instant>,
    retake_until: Option<Instant>,
}

const LOGIND: &str = "org.freedesktop.login1";
const OPERATION_IN_PROGRESS: &str = "org.freedesktop.login1.OperationInProgress";
/// How often, and for how long, to ask again for the inhibitor while logind
/// still reports the sleep operation as running after the wake-up.
const RETAKE_STEP: Duration = Duration::from_millis(100);
const RETAKE_LIMIT: Duration = Duration::from_secs(10);
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

impl SleepLock {
    fn start() -> Option<Self> {
        if program("nirulock").is_none() {
            log("lock-before-suspend provider unavailable (needs nirulock)");
            return None;
        }
        let mut s = SleepLock {
            bus: None,
            inhibitor: None,
            retry_at: None,
            backoff: Duration::from_secs(5),
            said_unavailable: false,
            locking: None,
            retake_at: None,
            retake_until: None,
        };
        s.connect();
        Some(s)
    }

    fn connect(&mut self) {
        self.retry_at = None;
        let result = (|| -> nirudbus::Result<nirudbus::Connection> {
            let mut bus = nirudbus::Connection::system()?;
            if !bus.unix_fds() {
                return Err(nirudbus::Error::Io(std::io::Error::other(
                    "the system bus does not pass file descriptors",
                )));
            }
            bus.add_match(&format!(
                "type='signal',sender='{LOGIND}',path='{LOGIND_PATH}',interface='{LOGIND_MANAGER}',member='PrepareForSleep'"
            ))?;
            Ok(bus)
        })();
        match result {
            Ok(bus) => {
                self.bus = Some(bus);
                if self.take_inhibitor() {
                    if self.said_unavailable {
                        log("lock before suspend: logind is reachable again");
                    }
                    self.said_unavailable = false;
                    self.backoff = Duration::from_secs(5);
                }
            }
            Err(e) => self.unavailable(&e.to_string()),
        }
    }

    fn unavailable(&mut self, why: &str) {
        if !self.said_unavailable {
            log(format!(
                "lock-before-suspend provider unavailable ({why}); trying again"
            ));
            self.said_unavailable = true;
        }
        self.bus = None;
        self.inhibitor = None;
        self.retry_at = Some(Instant::now() + self.backoff);
        self.backoff = (self.backoff * 2).min(Duration::from_secs(300));
    }

    /// Hold a delay inhibitor for sleep, as `systemd-inhibit --what=sleep
    /// --mode=delay --who=NIRU --why="Lock before suspend"` did.
    fn take_inhibitor(&mut self) -> bool {
        let Some(bus) = self.bus.as_mut() else {
            return false;
        };
        let call = nirudbus::Message::method_call(LOGIND, LOGIND_PATH, LOGIND_MANAGER, "Inhibit")
            .arg("sleep")
            .arg("NIRU")
            .arg("Lock before suspend")
            .arg("delay");
        match bus.call(call, Some(Duration::from_secs(10))) {
            Ok(mut reply) => match reply.take_fd(0) {
                Some(fd) => {
                    self.inhibitor = Some(fd);
                    self.retake_at = None;
                    self.retake_until = None;
                    true
                }
                None => {
                    self.unavailable("logind returned no inhibitor");
                    false
                }
            },
            Err(e) if e.name() == Some(OPERATION_IN_PROGRESS) => {
                // elogind sends PrepareForSleep(false) before it ends the
                // sleep operation and refuses new sleep inhibitors until then
                // (systemd-logind ends it first). Ask again shortly on the
                // same connection, so the next sleep is guarded again within
                // a moment instead of after a reconnect five seconds later.
                let now = Instant::now();
                let until = *self.retake_until.get_or_insert(now + RETAKE_LIMIT);
                if now < until {
                    self.retake_at = Some(now + RETAKE_STEP);
                } else {
                    self.retake_at = None;
                    self.retake_until = None;
                    self.unavailable(&format!("Inhibit: {e}"));
                }
                false
            }
            Err(e) => {
                self.unavailable(&format!("Inhibit: {e}"));
                false
            }
        }
    }

    /// Ask again for the inhibitor that logind refused right after a wake.
    fn retake(&mut self) {
        self.retake_at = None;
        if self.inhibitor.is_none() && self.bus.is_some() {
            self.take_inhibitor();
        }
    }

    fn fd(&self) -> Option<RawFd> {
        self.bus.as_ref().map(|b| b.as_raw_fd())
    }

    fn deadline(&self) -> Option<Instant> {
        match (self.retry_at, self.retake_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn has_pending(&self) -> bool {
        self.bus.as_ref().is_some_and(|b| b.has_pending())
    }

    /// Read the bus; true when the machine just woke up.
    fn read(&mut self) -> bool {
        let mut woke = false;
        loop {
            let Some(bus) = self.bus.as_mut() else {
                return woke;
            };
            match bus.try_receive() {
                Ok(Some(m)) => {
                    if m.is_signal(LOGIND_MANAGER, "PrepareForSleep") {
                        match m.bool(0) {
                            Some(true) => self.before_sleep(),
                            Some(false) => {
                                woke = true;
                                self.after_wake();
                            }
                            None => {}
                        }
                    }
                }
                Ok(None) => return woke,
                Err(e) => {
                    self.said_unavailable = false;
                    self.unavailable(&format!("system bus: {e}"));
                    return woke;
                }
            }
        }
    }

    /// Lock, wait for NIRULOCK's verified readiness, then let the sleep go
    /// on by closing the inhibitor. On its own thread, so the other parts
    /// keep running; the thread owns the inhibitor until the lock is up.
    fn before_sleep(&mut self) {
        self.retake_at = None;
        self.retake_until = None;
        let inhibitor = self.inhibitor.take();
        if let Some(previous) = self.locking.take() {
            let _ = previous.join();
        }
        let started = std::thread::Builder::new()
            .name("sleep-lock".into())
            .spawn(move || {
                let niructl = program("niructl").unwrap_or_else(|| {
                    std::env::current_exe()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|_| "niructl".into())
                });
                // Which session programs run, so the wake-up can start the
                // ones that die with the suspend (niructl autostart revive).
                run_bounded(&niructl, &["autostart", "snapshot"], Duration::from_secs(3));
                let locked = std::process::Command::new(&niructl)
                    .args(["lock", "--reason", "suspend"])
                    .stdin(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if !locked {
                    eprintln!("niruwm-session: lock failed; external suspend delay is finite and the system may sleep unlocked");
                    if let Some(send) = program("notify-send") {
                        let _ = std::process::Command::new(send)
                            .args([
                                "-a",
                                "NIRUX",
                                "-u",
                                "critical",
                                "Lock before suspend failed",
                                "The display locker did not become ready. The system may suspend unlocked.",
                            ])
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status();
                    }
                }
                drop(inhibitor);
            });
        match started {
            Ok(handle) => self.locking = Some(handle),
            Err(e) => log(format!("cannot start the lock before suspend: {e}")),
        }
    }

    fn after_wake(&mut self) {
        if self.inhibitor.is_none() {
            self.take_inhibitor();
        }
    }

    fn status(&self) -> String {
        if self.inhibitor.is_some() {
            "holding the logind delay inhibitor (NIRU, Lock before suspend)".into()
        } else if self.locking.as_ref().is_some_and(|h| !h.is_finished()) {
            "locking before sleep".into()
        } else if self.retake_at.is_some() {
            "taking the inhibitor again after the wake-up".into()
        } else {
            "logind not reachable; trying again".into()
        }
    }
}

/// Run a program and give up on it after `limit` (like `timeout 3 ...`).
fn run_bounded(program: &str, args: &[&str], limit: Duration) {
    let Ok(mut child) = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return;
    };
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

// ── Display watch ──────────────────────────────────────────────────────────

struct DisplayWatch {
    quiet: bool,
    seen: DisplaySeen,
    lid_was: Option<bool>,
    pending: Option<Instant>,
    slept: f64,
    woke_at: Option<Instant>,
    deferred: bool,
    retry_next: Option<u64>,
    last_step: Instant,
    /// Tries left to light a screen that stayed dark, and the usable
    /// connectors from before it came, so a later try still sees it as new.
    light_tries: u32,
    light_before: Option<Vec<String>>,
    _guard: WatchPidFile,
}

const DISPLAY_SETTLE: Duration = Duration::from_millis(700);
/// A screen that is still dark after lighting it (a monitor that answers
/// hotplug before it takes a mode) is tried again after 2, 4, 8, 16 and 32 s.
const DISPLAY_LIGHT_TRIES: u32 = 5;
/// Waking from sleep: some GPUs (amdgpu does a full reset) bring the
/// screens back in the server's default layout, without rotation. That is
/// not the user's choice, so for a short while after a wake a layout change
/// on the same screens restores the layout from before the sleep.
const DISPLAY_AFTER_SLEEP: Duration = Duration::from_secs(45);

impl DisplayWatch {
    fn start(quiet: bool) -> Started<Self> {
        let guard = match WatchPidFile::acquire(display_watch_pid_path(), std::process::id())
            .map_err(|e| StartError::Failed(e.to_string()))?
        {
            Some(guard) => guard,
            None => {
                return Err(StartError::Busy(
                    "display watch is already running for this display".into(),
                ))
            }
        };
        if !quiet {
            println!("display watch: waiting for RandR events");
        }
        let mut d = DisplayWatch {
            quiet,
            seen: DisplaySeen::read(),
            lid_was: None,
            pending: None,
            slept: suspended_seconds(),
            woke_at: None,
            deferred: false,
            retry_next: None,
            last_step: Instant::now(),
            light_tries: 0,
            light_before: None,
            _guard: guard,
        };
        d.lid_was = d.seen.lid;
        if display_read_file()
            .map(|file| file.automatic)
            .unwrap_or(false)
        {
            match display_auto_reconcile(DisplayTrigger::Start, quiet) {
                Ok(done) => d.deferred = !done,
                Err(error) => eprintln!("niructl: display watch: {error}"),
            }
            d.seen = DisplaySeen::read();
            d.retry_next = display_retry_next();
        }
        // A session that starts with nothing lit (an X server started
        // without screens, no greeter) gets a layout at once.
        let usable = d.seen.usable.clone();
        d.light(&usable);
        d.seen = DisplaySeen::read();
        Ok(Some(d))
    }

    /// Light a screen that came without a picture, or any screen when none
    /// shows the desktop; with automatic switching on or off. See
    /// `display_light_dark`. A screen still dark is tried again later.
    fn light(&mut self, before: &[String]) {
        let before = self.light_before.clone().unwrap_or_else(|| before.to_vec());
        match display_light_dark(&before, self.quiet) {
            Ok(true) if self.light_tries < DISPLAY_LIGHT_TRIES => {
                self.light_tries += 1;
                let wait = Duration::from_secs(1 << self.light_tries);
                self.light_before = Some(before);
                self.pending = Some(Instant::now() + wait);
                if !self.quiet {
                    println!(
                        "display watch: still no picture; trying again in {}s",
                        wait.as_secs()
                    );
                }
            }
            Ok(_) => {
                self.light_tries = 0;
                self.light_before = None;
            }
            Err(error) => eprintln!("niructl: display watch: {error}"),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let mut at = self.pending;
        let mut tighten = |t: Instant| at = Some(at.map_or(t, |a| a.min(t)));
        // Only the lid has no event the session can read without root, so
        // it is read once a second, and only while it can matter.
        if self.deferred || self.seen.lid_matters {
            tighten(self.last_step + Duration::from_secs(1));
        }
        if let Some(next) = self.retry_next {
            tighten(Instant::now() + Duration::from_secs(next.saturating_sub(now_secs()).max(1)));
        }
        at
    }

    /// One pass of the old loop after its poll.
    fn step(&mut self, mut events: bool) {
        self.last_step = Instant::now();
        let quiet = self.quiet;
        let slept_now = suspended_seconds();
        if woke_from_sleep(self.slept, slept_now) {
            self.woke_at = Some(Instant::now());
            events = true;
        }
        self.slept = slept_now;
        if events {
            self.pending = Some(Instant::now() + DISPLAY_SETTLE);
        }
        let lid_now = if self.seen.lid_matters {
            display_lid_closed()
        } else {
            None
        };
        if lid_closed_now(self.lid_was, lid_now) {
            lock_on_docked_lid_close();
        }
        self.lid_was = lid_now;
        if self.seen.lid_matters && self.pending.is_none() && display_lid_closed() != self.seen.lid
        {
            self.pending = Some(Instant::now() + Duration::from_millis(300));
        }
        if self.deferred && self.pending.is_none() && display_preview_read().is_none() {
            self.pending = Some(Instant::now());
        }
        // The file is read only when something is due, not on every lid poll.
        let due = self.pending.is_some_and(|at| Instant::now() >= at)
            || (self.pending.is_none() && self.retry_next.is_some_and(|next| now_secs() >= next));
        if !due {
            return;
        }
        let automatic = display_read_file()
            .map(|file| file.automatic)
            .unwrap_or(false);
        if automatic
            && self.pending.is_none()
            && self.retry_next.is_some_and(|next| now_secs() >= next)
        {
            if let Err(error) = display_auto_reconcile(DisplayTrigger::Retry, quiet) {
                eprintln!("niructl: display watch: {error}");
            }
            self.seen = DisplaySeen::read();
            self.retry_next = display_retry_next();
            return;
        }
        if !self.pending.is_some_and(|at| Instant::now() >= at) {
            return;
        }
        self.pending = None;
        let now_seen = DisplaySeen::read();
        if display_preview_read().is_some() {
            // Never act during a preview; look again when it has ended.
            self.deferred = true;
            return;
        }
        self.deferred = false;
        let after_sleep = self
            .woke_at
            .is_some_and(|at| at.elapsed() < DISPLAY_AFTER_SLEEP);
        if after_sleep && now_seen.set == self.seen.set && now_seen.layout != self.seen.layout {
            let restored = display_restore_after_sleep(quiet).unwrap_or_else(|error| {
                eprintln!("niructl: display watch: {error}");
                false
            });
            if !restored {
                let result = if automatic {
                    display_auto_reconcile(DisplayTrigger::Screens, quiet).map(|_| ())
                } else {
                    display_watch_reconcile(quiet, true)
                };
                if let Err(error) = result {
                    eprintln!("niructl: display watch: {error}");
                }
            }
            let before = self.seen.usable.clone();
            self.light(&before);
            self.seen = DisplaySeen::read();
            self.retry_next = if automatic {
                display_retry_next()
            } else {
                None
            };
            return;
        }
        let before = self.seen.usable.clone();
        if now_seen.set != self.seen.set || now_seen.usable != self.seen.usable {
            if automatic {
                match display_auto_reconcile(DisplayTrigger::Screens, quiet) {
                    Ok(done) => self.deferred = !done,
                    Err(error) => eprintln!("niructl: display watch: {error}"),
                }
            } else if now_seen.legacy != self.seen.legacy {
                let allow_startup = now_seen.connected != self.seen.connected;
                if let Err(error) = display_watch_reconcile(quiet, allow_startup) {
                    eprintln!("niructl: display watch: {error}");
                }
            }
        } else if now_seen.layout != self.seen.layout {
            if automatic {
                if let Err(error) = display_auto_observe() {
                    eprintln!("niructl: display watch: {error}");
                }
            } else if now_seen.legacy != self.seen.legacy {
                // A manual change keeps the user's choice; it only re-homes
                // windows, exactly as before the automation existed.
                let allow_startup = now_seen.connected != self.seen.connected;
                if let Err(error) = display_watch_reconcile(quiet, allow_startup) {
                    eprintln!("niructl: display watch: {error}");
                }
            }
            if !automatic {
                let _ = display_auto_observe();
            }
        }
        // The backstop, automatic switching on or off: a screen that came
        // back without a picture, or nothing lit at all, gets a layout.
        self.light(&before);
        // Record the settled state, so our own change does not look like a
        // new one when its RandR events arrive.
        self.seen = DisplaySeen::read();
        self.retry_next = if automatic {
            display_retry_next()
        } else {
            None
        };
    }

    fn status(&self) -> String {
        if self.seen.lid_matters {
            "watching RandR and hotplug events (reading the lid while docked)".into()
        } else {
            "watching RandR and hotplug events".into()
        }
    }
}

// ── Places ─────────────────────────────────────────────────────────────────

struct PlaceWatch {
    quiet: bool,
    events: RouteEvents,
    due: Option<Instant>,
    nothing_since: Option<Instant>,
    _pid: WatchPidFile,
}

const PLACE_SETTLE: Duration = Duration::from_millis(1500);

impl PlaceWatch {
    fn start(quiet: bool) -> Started<Self> {
        let pid = match WatchPidFile::acquire(place_watch_pid_path(), std::process::id())
            .map_err(|e| StartError::Failed(e.to_string()))?
        {
            Some(guard) => guard,
            None => return Err(StartError::Busy("place watch is already running".into())),
        };
        let events = RouteEvents::open().ok_or("cannot listen for network changes")?;
        // A new session: enter where the machine is now.
        match place_evaluate() {
            Ok((target, _)) => {
                if let Err(error) = place_transition(target.as_ref(), true, quiet) {
                    eprintln!("niructl: place watch: {error}");
                }
            }
            Err(error) => return Err(StartError::Failed(error.to_string())),
        }
        Ok(Some(PlaceWatch {
            quiet,
            events,
            due: None,
            nothing_since: None,
            _pid: pid,
        }))
    }

    fn leave_after() -> Duration {
        Duration::from_secs(place::LEAVE_AFTER_SECS)
    }

    fn deadline(&self) -> Option<Instant> {
        [
            self.due,
            self.nothing_since.map(|at| at + Self::leave_after()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn step(&mut self, route: bool) {
        if route {
            self.due = Some(Instant::now() + PLACE_SETTLE);
            return;
        }
        let now = Instant::now();
        let settle_done = self.due.is_some_and(|at| now >= at);
        let leave_done = self
            .nothing_since
            .is_some_and(|at| now >= at + Self::leave_after());
        if !settle_done && !leave_done {
            return;
        }
        self.due = None;
        let target = match place_evaluate() {
            Ok((target, _)) => target,
            Err(error) => {
                eprintln!("niructl: place watch: {error}");
                return;
            }
        };
        let current = place_state().current;
        if target.is_none() && current.is_some() {
            // Not known for a moment: leave only when it stays that way.
            match self.nothing_since {
                Some(at) if now >= at + Self::leave_after() => self.nothing_since = None,
                Some(_) => return,
                None => {
                    self.nothing_since = Some(now);
                    return;
                }
            }
        } else {
            self.nothing_since = None;
        }
        if let Err(error) = place_transition(target.as_ref(), false, self.quiet) {
            eprintln!("niructl: place watch: {error}");
        }
    }
}

// ── The X connection the parts share ───────────────────────────────────────

struct X {
    c: RustConnection,
    root: Window,
    studio_atom: Atom,
    /// Root property events selected (only while studio mode matters).
    watching_root: bool,
}

impl X {
    fn open(randr: bool) -> Option<Self> {
        std::env::var_os("DISPLAY")?;
        let (c, screen) = x11rb::connect(None).ok()?;
        let root = c.setup().roots[screen].root;
        if randr {
            let ok = c
                .randr_query_version(1, 5)
                .ok()
                .and_then(|r| r.reply().ok());
            if ok.is_some() {
                let _ = c.randr_select_input(
                    root,
                    x11rb::protocol::randr::NotifyMask::SCREEN_CHANGE
                        | x11rb::protocol::randr::NotifyMask::OUTPUT_CHANGE
                        | x11rb::protocol::randr::NotifyMask::CRTC_CHANGE,
                );
            }
        }
        let studio_atom = ipc(&c).ok()?.get(studio::SWITCH);
        let _ = c.flush();
        Some(X {
            c,
            root,
            studio_atom,
            watching_root: false,
        })
    }

    fn studio_on(&self) -> bool {
        self.c
            .get_property(false, self.root, self.studio_atom, AtomEnum::ANY, 0, 16)
            .ok()
            .and_then(|r| r.reply().ok())
            .is_some_and(|r| String::from_utf8_lossy(&r.value).trim() == "on")
    }

    /// Root property events cost a wake-up on every focus change, so they
    /// are selected only while a part waits for studio mode to end.
    fn watch_root(&mut self, on: bool) {
        if on == self.watching_root {
            return;
        }
        let mask = if on {
            EventMask::PROPERTY_CHANGE
        } else {
            EventMask::NO_EVENT
        };
        let _ = self.c.change_window_attributes(
            self.root,
            &ChangeWindowAttributesAux::new().event_mask(mask),
        );
        let _ = self.c.flush();
        self.watching_root = on;
    }

    fn drain(&self, w: &mut Wake) -> bool {
        let mut alive = true;
        loop {
            match self.c.poll_for_event() {
                Ok(Some(event)) => match event {
                    x11rb::protocol::Event::RandrScreenChangeNotify(_)
                    | x11rb::protocol::Event::RandrNotify(_) => w.randr = true,
                    x11rb::protocol::Event::PropertyNotify(e)
                        if e.window == self.root && e.atom == self.studio_atom =>
                    {
                        w.studio = true
                    }
                    _ => {}
                },
                Ok(None) => break,
                Err(_) => {
                    alive = false;
                    break;
                }
            }
        }
        alive
    }
}

use x11rb::rust_connection::RustConnection;

// ── The daemon ─────────────────────────────────────────────────────────────

pub(crate) struct Options {
    pub parts: Vec<Part>,
    pub quiet: bool,
    /// Started as one of the old single-purpose commands: a part that cannot
    /// run ends the command with its old message instead of a log line.
    pub legacy: bool,
}

struct Daemon {
    opts: Options,
    x: Option<X>,
    uevents: Option<DrmUevents>,
    inotify: Option<Inotify>,
    config_wd: Option<i32>,
    config_parent_wd: Option<i32>,
    supply_wds: Vec<i32>,
    mono: Option<OwnedFd>,
    real: Option<OwnedFd>,
    source: String,
    next_power_look: Option<Instant>,
    nightlight: Option<Nightlight>,
    power: Option<Power>,
    display: Option<DisplayWatch>,
    place: Option<PlaceWatch>,
    sleep_lock: Option<SleepLock>,
    frugal: Option<Frugal>,
    studio: Option<StudioWatch>,
    /// Parts another process holds; tried again later.
    waiting: Vec<Part>,
    retry_parts_at: Option<Instant>,
    status_written: String,
}

impl Daemon {
    fn wants(&self, p: Part) -> bool {
        self.opts.parts.contains(&p)
    }

    fn studio_on(&self) -> bool {
        self.x.as_ref().is_some_and(X::studio_on)
    }

    /// Start one part. Err for one another process holds.
    fn start_part(&mut self, p: Part) -> std::result::Result<(), StartError> {
        let quiet = self.opts.quiet;
        match p {
            Part::Nightlight => self.nightlight = Nightlight::start()?,
            Part::Power => {
                let studio = self.studio_on();
                self.power = Power::start(studio, &self.source)?;
            }
            Part::Display => self.display = DisplayWatch::start(quiet)?,
            Part::Place => self.place = PlaceWatch::start(quiet)?,
            Part::SleepLock => self.sleep_lock = SleepLock::start(),
            Part::Frugal => {
                if self.source != "unknown" {
                    self.frugal = Frugal::start(self.x.as_ref());
                    if let (Some(f), Some(x)) = (self.frugal.as_mut(), self.x.as_ref()) {
                        let studio = x.studio_on();
                        f.look(x, &self.source, studio, false);
                    }
                }
            }
            Part::Studio => {
                self.studio = StudioWatch::start(self.x.as_ref(), self.inotify.as_ref())?;
            }
        }
        Ok(())
    }

    fn running(&self, p: Part) -> bool {
        match p {
            Part::Nightlight => self.nightlight.is_some(),
            Part::Power => self.power.is_some(),
            Part::Display => self.display.is_some(),
            Part::Place => self.place.is_some(),
            Part::SleepLock => self.sleep_lock.is_some(),
            Part::Frugal => self.frugal.is_some(),
            Part::Studio => self.studio.is_some(),
        }
    }

    fn watch_config(&mut self) {
        let Some(ino) = self.inotify.as_ref() else {
            return;
        };
        if self.config_wd.is_none() {
            self.config_wd = ino.watch(&config::directory(), CONFIG_MASK);
        }
        if self.config_wd.is_none() && self.config_parent_wd.is_none() {
            // The directory does not exist yet: wait for it in its parent.
            if let Some(parent) = config::directory().parent() {
                self.config_parent_wd = ino.watch(parent, libc::IN_CREATE | libc::IN_MOVED_TO);
            }
        }
    }

    /// A test fixture's power supply is a normal directory, where file
    /// changes come as inotify events instead of uevents. Not for /sys.
    fn watch_supply(&mut self) {
        let Some(ino) = self.inotify.as_ref() else {
            return;
        };
        let root = power_supply_root();
        if root.starts_with("/sys") {
            return;
        }
        if let Some(wd) = ino.watch(&root, CONFIG_MASK) {
            self.supply_wds.push(wd);
        }
        if let Ok(entries) = fs::read_dir(&root) {
            for e in entries.flatten() {
                if let Some(wd) = ino.watch(&e.path(), CONFIG_MASK | libc::IN_MODIFY) {
                    self.supply_wds.push(wd);
                }
            }
        }
    }

    fn write_status(&mut self) {
        let mut lines = vec![format!("pid: {}", std::process::id())];
        for p in Part::ALL {
            if !self.wants(p) {
                continue;
            }
            let text = match p {
                Part::Nightlight => self.nightlight.as_ref().map(Nightlight::status),
                Part::Power => self.power.as_ref().map(Power::status),
                Part::Display => self.display.as_ref().map(DisplayWatch::status),
                Part::Place => self
                    .place
                    .as_ref()
                    .map(|_| "watching route changes".to_string()),
                Part::SleepLock => self.sleep_lock.as_ref().map(SleepLock::status),
                Part::Frugal => self.frugal.as_ref().map(|f| f.status(&self.source)),
                Part::Studio => self.studio.as_ref().map(StudioWatch::status),
            };
            let text = text.unwrap_or_else(|| {
                if self.waiting.contains(&p) {
                    "waiting: another process runs it".into()
                } else {
                    "not used here".into()
                }
            });
            lines.push(format!("{}: {text}", p.name()));
        }
        let text = lines.join("\n") + "\n";
        if text == self.status_written {
            return;
        }
        let path = status_path();
        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, &text).is_ok() && fs::rename(&tmp, &path).is_ok() {
            self.status_written = text;
        }
    }

    fn deadline(&self) -> Option<Instant> {
        [
            self.display.as_ref().and_then(DisplayWatch::deadline),
            self.place.as_ref().and_then(PlaceWatch::deadline),
            self.sleep_lock.as_ref().and_then(SleepLock::deadline),
            self.next_power_look,
            self.retry_parts_at,
            self.studio.as_ref().and_then(StudioWatch::deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn uses_power_source(&self) -> bool {
        self.source != "unknown"
            && (self.power.is_some() || self.frugal.is_some() || self.studio.is_some())
    }

    fn run(&mut self) -> Result<()> {
        loop {
            if !Part::ALL.iter().any(|p| self.running(*p)) && self.waiting.is_empty() {
                return Ok(());
            }
            // Root property events only while studio mode matters.
            let want_root = self.power.as_ref().is_some_and(|p| p.pending)
                || self.frugal.as_ref().is_some_and(|f| f.restore_waiting);
            if let Some(x) = self.x.as_mut() {
                x.watch_root(want_root);
            }
            self.write_status();
            let deadline = self.deadline();
            if let Some(mono) = &self.mono {
                arm_relative(
                    mono,
                    deadline.map(|d| d.saturating_duration_since(Instant::now())),
                );
            }
            if let Some(real) = &self.real {
                arm_realtime(real, self.nightlight.as_ref().and_then(|n| n.next));
            }
            let fds = [
                self.x.as_ref().map(|x| x.c.stream().as_raw_fd()),
                self.uevents.as_ref().map(|u| u.fd),
                self.place.as_ref().map(|p| p.events.fd),
                self.inotify.as_ref().map(|i| i.fd.as_raw_fd()),
                self.mono.as_ref().map(|t| t.as_raw_fd()),
                self.real.as_ref().map(|t| t.as_raw_fd()),
                self.sleep_lock.as_ref().and_then(SleepLock::fd),
                self.studio.as_ref().and_then(StudioWatch::fd),
            ];
            let mut pfds: Vec<libc::pollfd> = fds
                .iter()
                .map(|fd| libc::pollfd {
                    fd: fd.unwrap_or(-1),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            // Messages that already sit in a buffer do not make a socket
            // readable again: look without sleeping then.
            let buffered = self.sleep_lock.as_ref().is_some_and(SleepLock::has_pending);
            let mut w = Wake::default();
            if let Some(x) = self.x.as_ref() {
                if !x.drain(&mut w) {
                    return Err("the X connection was lost".into());
                }
            }
            let timeout = if buffered || w.randr || w.studio {
                0
            } else if self.mono.is_some() {
                -1
            } else {
                deadline.map_or(-1, |d| {
                    d.saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(i32::MAX as u128) as i32
                })
            };
            // SAFETY: valid pollfd array; unused slots carry fd -1.
            let n = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout) };
            if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return Err(std::io::Error::last_os_error().into());
            }
            let ready = |i: usize| pfds[i].fd >= 0 && pfds[i].revents != 0;
            if ready(0) {
                if let Some(x) = self.x.as_ref() {
                    if !x.drain(&mut w) {
                        return Err("the X connection was lost".into());
                    }
                }
            }
            if ready(1) {
                if let Some(u) = self.uevents.as_ref() {
                    let (drm, power) = drain_uevents(u);
                    w.drm = drm;
                    w.power_source = power;
                }
            }
            if ready(2) {
                w.route = self
                    .place
                    .as_ref()
                    .is_some_and(|p| p.events.wait(Some(Duration::ZERO)));
            }
            if ready(3) {
                let wds = self
                    .inotify
                    .as_ref()
                    .map(Inotify::drain)
                    .unwrap_or_default();
                for wd in wds {
                    if Some(wd) == self.config_wd {
                        w.config = true;
                    } else if Some(wd) == self.config_parent_wd {
                        self.watch_config();
                        w.config = true;
                    } else if self.supply_wds.contains(&wd) {
                        w.power_source = true;
                    } else if self.studio.as_ref().and_then(|st| st.nudge_wd) == Some(wd) {
                        w.studio_nudge = true;
                    }
                }
            }
            if ready(4) {
                if let Some(t) = self.mono.as_ref() {
                    drain_timer(t);
                }
            }
            if ready(5) {
                if let Some(t) = self.real.as_ref() {
                    w.nightlight_timer = drain_timer(t);
                }
            }
            if ready(6) || buffered {
                if let Some(s) = self.sleep_lock.as_mut() {
                    w.resumed |= s.read();
                }
            }
            if ready(7) {
                if let Some(st) = self.studio.as_mut() {
                    st.read(self.x.as_ref());
                }
            }
            self.dispatch(w);
        }
    }

    fn dispatch(&mut self, mut w: Wake) {
        let now = Instant::now();
        if let Some(s) = self.sleep_lock.as_mut() {
            if s.retry_at.is_some_and(|at| now >= at) {
                s.connect();
            } else if s.retake_at.is_some_and(|at| now >= at) {
                s.retake();
            }
        }
        if self.retry_parts_at.is_some_and(|at| now >= at) {
            self.retry_parts_at = None;
            let waiting = std::mem::take(&mut self.waiting);
            for p in waiting {
                match self.start_part(p) {
                    Ok(()) => {
                        if self.running(p) {
                            log(format!("{} started", p.name()));
                        }
                    }
                    Err(StartError::Busy(_)) => self.waiting.push(p),
                    Err(StartError::Failed(e)) => log(format!("{}: {e}", p.name())),
                }
            }
            if !self.waiting.is_empty() {
                self.retry_parts_at = Some(Instant::now() + PART_RETRY);
            }
        }
        // The power source: on a uevent, a fixture change, a resume, or the
        // slow safety look.
        if self.uses_power_source() {
            let safety = self.next_power_look.is_some_and(|at| now >= at);
            if w.power_source || w.resumed || safety || w.studio {
                let source = power_source();
                if source != self.source {
                    w.power_source = true;
                }
                self.source = source;
                let studio = self.studio_on();
                if let Some(p) = self.power.as_mut() {
                    p.look(&self.source, studio);
                }
                if let (Some(f), Some(x)) = (self.frugal.as_mut(), self.x.as_ref()) {
                    f.look(x, &self.source, studio, false);
                }
                if w.power_source {
                    if let (Some(st), Some(x)) = (self.studio.as_mut(), self.x.as_ref()) {
                        st.look(x);
                        st.plugged(x);
                    }
                }
            }
            if safety || self.next_power_look.is_none() {
                self.next_power_look = Some(now + POWER_SAFETY);
            }
        }
        if let (Some(st), Some(x)) = (self.studio.as_mut(), self.x.as_ref()) {
            if w.studio_nudge || w.studio {
                st.look(x);
            }
            st.tick(now, Some(x));
        }
        if w.config {
            if let Some(st) = self.studio.as_mut() {
                st.config_changed();
            }
            if let (Some(f), Some(x)) = (self.frugal.as_mut(), self.x.as_ref()) {
                let studio = x.studio_on();
                f.look(x, &self.source, studio, true);
            }
            let studio = self.studio_on();
            if let Some(p) = self.power.as_mut() {
                p.config_changed(&self.source, studio);
            }
        }
        if let Some(n) = self.nightlight.as_mut() {
            n.wake(&w);
        }
        if let Some(d) = self.display.as_mut() {
            d.step(w.randr || w.drm);
        }
        if let Some(p) = self.place.as_mut() {
            p.step(w.route);
        }
        flush_notices();
    }
}

/// Run the daemon (or one old watcher) until it is stopped.
pub(crate) fn run(opts: Options) -> Result<()> {
    // One daemon per display. The single-part commands rely on their own
    // locks, as before.
    let _session_guard = if opts.legacy {
        None
    } else {
        match WatchPidFile::acquire(session_pid_path(), std::process::id())? {
            Some(guard) => Some(guard),
            None => {
                if !opts.quiet {
                    println!("a session daemon already runs for this display");
                }
                return Ok(());
            }
        }
    };
    let needs_x = opts
        .parts
        .iter()
        .any(|p| matches!(p, Part::Display | Part::Frugal | Part::Power | Part::Studio));
    let x = if needs_x {
        X::open(opts.parts.contains(&Part::Display))
    } else {
        None
    };
    let mut d = Daemon {
        x,
        uevents: None,
        inotify: Inotify::open(),
        config_wd: None,
        config_parent_wd: None,
        supply_wds: Vec::new(),
        mono: timerfd(libc::CLOCK_MONOTONIC),
        real: timerfd(libc::CLOCK_REALTIME),
        source: power_source(),
        next_power_look: None,
        nightlight: None,
        power: None,
        display: None,
        place: None,
        sleep_lock: None,
        frugal: None,
        studio: None,
        waiting: Vec::new(),
        retry_parts_at: None,
        status_written: String::new(),
        opts,
    };
    if d.wants(Part::Display) && d.x.is_none() {
        return Err("cannot connect to the X display".into());
    }
    if d.opts
        .parts
        .iter()
        .any(|p| matches!(p, Part::Power | Part::Display | Part::Frugal | Part::Studio))
    {
        d.uevents = DrmUevents::open();
    }
    d.watch_config();
    let parts = d.opts.parts.clone();
    for p in parts {
        match d.start_part(p) {
            Ok(()) => {}
            Err(StartError::Busy(e)) if d.opts.legacy => {
                if !d.opts.quiet || p == Part::Power {
                    println!("{e}");
                }
                return Ok(());
            }
            Err(StartError::Failed(e)) if d.opts.legacy => return Err(e.into()),
            Err(StartError::Busy(e)) => {
                log(format!("{}: {e}; trying again later", p.name()));
                d.waiting.push(p);
                d.retry_parts_at = Some(Instant::now() + PART_RETRY);
            }
            Err(StartError::Failed(e)) => log(format!("{}: {e}", p.name())),
        }
    }
    if d.uses_power_source() {
        d.watch_supply();
    }
    if !d.opts.legacy {
        let running: Vec<&str> = Part::ALL
            .iter()
            .filter(|p| d.running(**p))
            .map(|p| p.name())
            .collect();
        log(format!("running: {}", running.join(", ")));
    }
    // What starting changed (frugal mode at a login on battery).
    flush_notices();
    let result = d.run();
    let _ = fs::remove_file(status_path());
    result
}

/// `niructl session [run] [--quiet] [--no-sleep-lock] [--only a,b]` and
/// `niructl session status`.
pub(crate) fn command(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("run");
    match sub {
        "status" => {
            let pid = fs::read_to_string(session_pid_path())
                .ok()
                .and_then(|t| t.trim().parse::<u32>().ok())
                .filter(|pid| watcher_alive(*pid));
            match pid {
                Some(pid) => {
                    println!("session daemon: running (pid {pid})");
                    match fs::read_to_string(status_path()) {
                        Ok(text) => {
                            for line in text.lines().filter(|l| !l.starts_with("pid:")) {
                                println!("  {line}");
                            }
                        }
                        Err(_) => println!("  (no status yet)"),
                    }
                }
                None => println!("session daemon: not running on this display"),
            }
            println!("frugal: {}", frugal_now());
            Ok(())
        }
        "run" | "--quiet" | "--no-sleep-lock" | "--only" => {
            let quiet = args.iter().any(|a| a == "--quiet");
            let mut parts: Vec<Part> = Part::ALL.to_vec();
            if let Some(at) = args.iter().position(|a| a == "--only") {
                let list = args.get(at + 1).ok_or("--only needs a list of parts")?;
                parts = Vec::new();
                for name in list.split(',').filter(|n| !n.is_empty()) {
                    parts.push(Part::parse(name).ok_or_else(|| {
                        format!(
                            "unknown part {name:?}: nightlight, power, display, place, sleep-lock, frugal or studio"
                        )
                    })?);
                }
            }
            if args.iter().any(|a| a == "--no-sleep-lock") {
                parts.retain(|p| *p != Part::SleepLock);
            }
            run(Options {
                parts,
                quiet,
                legacy: false,
            })
        }
        _ => Err("usage: niructl session [run] [--quiet] [--no-sleep-lock] [--only PART,...] | session status".into()),
    }
}

/// Frugal mode as the session sees it now.
pub(crate) fn frugal_now() -> String {
    let source = power_source();
    let battery = Config::load().map(|c| c.battery).unwrap_or_default();
    let active = X::open(false)
        .and_then(|x| root_text(&x.c, x.root, FRUGAL_PROPERTY))
        .is_some_and(|v| v == b"1");
    frugal_line(battery.frugal, battery.frugal_compositor, active, &source)
}

/// `niructl frugal [status]`.
pub(crate) fn frugal_command(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str).unwrap_or("status") {
        "status" => {
            println!("frugal: {}", frugal_now());
            Ok(())
        }
        _ => Err(
            "usage: niructl frugal [status] (set [battery] frugal = true|false in config.toml)"
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_of_one_wake_are_one_notification() {
        let frugal = Notice {
            summary: "Frugal mode on: on battery".into(),
            detail: "Compositor stopped.".into(),
            how: BATTERY_HOW,
            setting: FRUGAL_SETTING,
        };
        let cfg = crate::config::BatteryConfig::default();
        let power = power_notice(
            &cfg,
            "battery",
            false,
            false,
            "on battery: power profile balanced",
        )
        .expect("a profile was chosen");
        assert_eq!(power.summary, "Power profile balanced: on battery");
        let (summary, body, setting) = combine(&[frugal.clone(), power]).unwrap();
        assert_eq!(
            summary,
            "Frugal mode on: on battery; Power profile balanced: on battery"
        );
        // Both details, and the shared "where to change it" once.
        assert_eq!(body.matches(BATTERY_HOW).count(), 1);
        assert!(body.starts_with("Compositor stopped.\n"));
        assert_eq!(setting, FRUGAL_SETTING);
        assert!(combine(&[]).is_none());
        let args = notice_args(&summary, &body, setting);
        assert!(args.windows(2).any(|w| w == ["-c", "x-nirux.auto"]));
        assert!(args.contains(
            &"string:x-nirux-open:nirusettings --show niruwm:battery.frugal".to_string()
        ));
        assert_eq!(args.last(), Some(&body));
    }

    #[test]
    fn the_power_notice_only_says_what_the_source_chose() {
        let cfg = crate::config::BatteryConfig::default();
        assert!(power_notice(&cfg, "ac", false, false, "on ac: power profile balanced").is_some());
        assert_eq!(
            power_notice(&cfg, "ac", false, false, "on ac: power profile balanced")
                .unwrap()
                .summary,
            "Power profile balanced: on AC"
        );
        // Studio mode holds it, or the profile was left alone.
        assert!(power_notice(
            &cfg,
            "battery",
            false,
            true,
            "studio mode holds the power profile"
        )
        .is_none());
        let keep = crate::config::BatteryConfig {
            profile_on_ac: "keep".into(),
            ..Default::default()
        };
        assert!(power_notice(
            &keep,
            "ac",
            false,
            false,
            "on ac: the power profile is left alone (keep)"
        )
        .is_none());
        // 0.53: power-saver only once the battery is low, and it says so.
        let low = power_notice(
            &cfg,
            "battery",
            true,
            false,
            "on battery: power profile power-saver",
        )
        .expect("low battery chose power-saver");
        assert_eq!(low.summary, "Power profile power-saver: battery below 30 %");
        assert!(power_notice(
            &cfg,
            "battery",
            false,
            false,
            "on battery: power profile power-saver"
        )
        .is_none());
    }

    #[test]
    fn the_night_light_says_evening_and_morning() {
        let nl = crate::config::NightlightConfig {
            mode: "gradual".into(),
            ..Default::default()
        };
        let evening = nightlight_notice(&nl, true);
        assert_eq!(evening.summary, "Night light: evening");
        assert!(evening.detail.contains(&nl.temperature.to_string()));
        assert_eq!(evening.setting, NIGHTLIGHT_SETTING);
        assert_eq!(
            nightlight_notice(&nl, false).summary,
            "Night light off for the day"
        );
        let fixed = crate::config::NightlightConfig {
            mode: "fixed".into(),
            ..Default::default()
        };
        assert_eq!(nightlight_notice(&fixed, true).summary, "Night light on");
    }

    #[test]
    fn notices_can_be_switched_off() {
        let c: Config = toml::from_str("[notices]\nauto_changes = false\n").unwrap();
        assert!(!c.notices.auto_changes);
        assert!(Config::default().notices.auto_changes);
    }

    #[test]
    fn frugal_is_only_on_battery_and_when_allowed() {
        assert!(frugal_wanted(true, "battery"));
        assert!(!frugal_wanted(true, "ac"));
        assert!(!frugal_wanted(true, "unknown"));
        assert!(!frugal_wanted(false, "battery"));
        assert!(frugal_line(true, true, true, "battery").starts_with("on "));
        assert!(frugal_line(true, false, true, "battery").contains("the compositor stays on"));
        assert!(frugal_line(true, true, false, "ac").starts_with("off (on ac"));
        assert_eq!(
            frugal_line(false, true, false, "battery"),
            "off ([battery] frugal = false)"
        );
        assert_eq!(
            frugal_line(true, true, false, "unknown"),
            "off (no system battery)"
        );
    }

    /// niruxwork 2026-12-10: the log said "screensaver/lock animation off"
    /// although both keep their look unless their own battery saver is on.
    #[test]
    fn frugal_says_only_what_it_does() {
        let plain = frugal_effects((false, false), "compositor stopped");
        assert_eq!(
            plain,
            "the bar's title stops scrolling, the screensaver and lock screen keep their look, compositor stopped"
        );
        assert!(!plain.contains("animation off"));
        assert!(
            frugal_effects((true, true), "").ends_with("the screensaver and lock screen are still")
        );
        assert!(frugal_effects((true, false), "").contains("the lock screen keeps its look"));
        assert!(frugal_effects((false, true), "").contains("the screensaver keeps its look"));
        assert!(frugal_effects(
            (false, false),
            "compositor kept ([battery] frugal_compositor = false)"
        )
        .ends_with("compositor kept ([battery] frugal_compositor = false)"));
    }

    #[test]
    fn parts_have_unique_names() {
        for p in Part::ALL {
            assert_eq!(Part::parse(p.name()), Some(p));
        }
        assert_eq!(Part::parse("nope"), None);
    }

    fn light(text: &str) -> NightLight {
        NightLight::new(&Config::from_text(text).unwrap())
    }

    #[test]
    fn the_night_light_sleeps_until_the_minute_before_a_fixed_change() {
        let l = light("[nightlight]\nmode = \"fixed\"\non = \"19:00\"\noff = \"07:00\"\n");
        let at = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
        assert!(!l.scheduled_at(at("2026-12-10 18:59:00")).unwrap().1);
        assert!(l.scheduled_at(at("2026-12-10 19:00:00")).unwrap().1);
        assert!(l.scheduled_at(at("2026-12-11 06:59:59")).unwrap().1);
        assert!(!l.scheduled_at(at("2026-12-11 07:00:00")).unwrap().1);
        // Manual never wakes; solar keeps the old step.
        assert_eq!(
            light("[nightlight]\nmode = \"manual\"\n").next_change(),
            None
        );
        assert_eq!(
            light("[nightlight]\nmode = \"solar\"\n").next_change(),
            Some(NIGHTLIGHT_STEP)
        );
    }
}
