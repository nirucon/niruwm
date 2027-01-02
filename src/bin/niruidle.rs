//! niruidle: the NIRU idle ladder.
//!
//! Watches how long the screen has been idle and runs, one after another:
//!
//!   1. niruscreensaver (or a blank screen when it is not installed)
//!   2. the screen locker (nirulock, NIRULOCK, or slock)
//!   3. display off
//!
//! Each step has an AC and a battery time (`[idle] *_battery`, NIRUWM
//! 0.48): by default the screensaver after 15 minutes, the lock 5 minutes
//! later and the display off 5 minutes after the lock on AC, and 2 and 2
//! minutes on battery. The power source is looked at on every step and on
//! power_supply uevents, so plugging in or out changes the times at once,
//! also while the screensaver or the lock is up: a step whose new time has
//! already passed comes at once. The display goes off that long after the
//! lock started or after the last input at the lock screen, whichever is
//! later, so a lock started by hand (Super+L) gets the same delay.
//!
//! Idle time is the time since the last real input: keys, buttons, pointer
//! motion and touch from any device, read as raw XInput 2 events on the root
//! window. A program cannot reset it: `XResetScreenSaver` and
//! `ForceScreenSaver(Reset)`, which browsers and games call to keep a screen
//! awake, only reset the X server's own clock (MIT-SCREEN-SAVER). Programs
//! that want the screen to stay on ask over D-Bus (`org.freedesktop.ScreenSaver`
//! Inhibit), which is shown in `niructl idle status`. Without XInput 2 the
//! MIT-SCREEN-SAVER idle time is used as before.
//!
//! The times are read from `~/.config/niruui/screensaver.toml`, the same file
//! NIRUSCREENSAVER uses, so the settings describe the whole sequence in one
//! place. This exists so the ladder works on a clean install with no
//! `xidlehook`, `xprintidle` or shell glue.

#[path = "../stdout.rs"]
#[macro_use]
mod stdout;
use std::{
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection as _},
    protocol::{
        dpms::{ConnectionExt as _, DPMSMode},
        screensaver::ConnectionExt as _,
        xinput,
        xinput::ConnectionExt as _,
        xproto::*,
        Event,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

#[allow(dead_code)]
#[path = "../bindings.rs"]
mod bindings;
#[allow(dead_code)] // shared with niructl/niruwm; only the [idle] reader is used here
#[path = "../config.rs"]
mod config;
#[path = "../idle_bus.rs"]
mod idle_bus;
#[path = "../kvm.rs"]
mod kvm;
#[allow(dead_code)]
#[path = "../layout.rs"]
mod layout;
#[path = "../proximity.rs"]
mod proximity;

/// How often the idle time is checked. Five seconds is precise enough for a
/// fifteen minute timer and costs nothing.
const POLL: Duration = Duration::from_secs(5);

/// The longest sleep before the ladder has started (no screensaver, blank,
/// lock, display off, inhibition or proximity lock): the loop otherwise
/// sleeps until the next step is due, since input only makes that step
/// later. A changed configuration and programs' D-Bus requests wake it at
/// once (see [`Wake`]), so this is only a safety net.
const IDLE_MAX: Duration = Duration::from_secs(60);

/// What the idle loop sleeps on instead of a fixed tick: a pipe the D-Bus
/// thread writes to on every request that matters, and an inotify watch on
/// the shared configuration's folder (`niructl timing set` and editors).
struct Wake {
    /// (read end, write end)
    pipe: Option<(std::os::fd::RawFd, std::os::fd::RawFd)>,
    inotify: Option<std::os::fd::RawFd>,
    /// Power supply uevents (see [`power_events`]).
    power: Option<nirux_ipc::uevent::UeventSocket>,
    /// Folders whose files matter; a missing one is watched through its
    /// nearest existing parent until it appears.
    folders: Vec<std::path::PathBuf>,
}

impl Wake {
    fn new(folders: Vec<std::path::PathBuf>) -> Self {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` has room for the two descriptors.
        let pipe = (unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) }
            == 0)
            .then_some((fds[0], fds[1]));
        // SAFETY: plain syscall; checked below.
        let inotify = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        let wake = Self {
            pipe,
            inotify: (inotify >= 0).then_some(inotify),
            power: None,
            folders,
        };
        wake.watch();
        wake
    }

    fn write_end(&self) -> Option<std::os::fd::RawFd> {
        self.pipe.map(|(_, w)| w)
    }

    /// Watch each folder, or its nearest existing parent while it is missing.
    /// Adding a watch that exists already is harmless (same descriptor).
    fn watch(&self) {
        let Some(fd) = self.inotify else { return };
        for folder in &self.folders {
            let Some(existing) = folder.ancestors().find(|p| p.is_dir()) else {
                continue;
            };
            let Ok(path) = std::ffi::CString::new(existing.as_os_str().as_encoded_bytes()) else {
                continue;
            };
            let mask = libc::IN_CLOSE_WRITE
                | libc::IN_MOVED_TO
                | libc::IN_MOVED_FROM
                | libc::IN_CREATE
                | libc::IN_DELETE;
            // SAFETY: valid descriptor and NUL-terminated path.
            unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) };
        }
    }

    /// Sleep at most `limit`; return early when something above happened
    /// or the X connection `x` has events (root property changes: the
    /// session inhibition).
    fn sleep(&self, limit: Duration, x: std::os::fd::RawFd) {
        let fd_of = |fd: Option<std::os::fd::RawFd>| libc::pollfd {
            fd: fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        };
        use std::os::fd::AsRawFd as _;
        let power = self.power.as_ref().map(|p| p.as_raw_fd());
        let mut fds = [
            fd_of(self.pipe.map(|(r, _)| r)),
            fd_of(self.inotify),
            fd_of(Some(x)),
            fd_of(power),
        ];
        let ms = i32::try_from(limit.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: valid pollfd entries (a negative fd is ignored).
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if n <= 0 {
            return;
        }
        let mut buf = [0u8; 4096];
        for (entry, fd) in fds[..2]
            .iter()
            .zip([self.pipe.map(|(r, _)| r), self.inotify])
        {
            if let (true, Some(fd)) = (entry.revents != 0, fd) {
                // SAFETY: reads into a local buffer until the descriptor is empty.
                while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
            }
        }
        if fds[1].revents != 0 {
            // A folder that appeared gets its own watch.
            self.watch();
        }
        if let (true, Some(fd)) = (fds[3].revents != 0, power) {
            // Only that something changed matters; the loop reads sysfs.
            // SAFETY: nonblocking socket, local buffer.
            while unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) } > 0 {}
        }
    }
}

/// Read the events queued on the ladder's X connection (root property
/// changes) and sleep through [`Wake::sleep`] unless one of them is the
/// session inhibition or the studio switch, which the loop then looks at
/// at once.
fn nap(wake: &Wake, conn: &RustConnection, inhibit: [Atom; 2], limit: Duration) {
    use std::os::fd::AsRawFd;
    let pending = |conn: &RustConnection| {
        let mut relevant = false;
        while let Ok(Some(event)) = conn.poll_for_event() {
            relevant |= matches!(event, Event::PropertyNotify(e) if e.atom != 0 && inhibit.contains(&e.atom));
        }
        relevant
    };
    if pending(conn) {
        return;
    }
    wake.sleep(limit, conn.stream().as_raw_fd());
}

/// At most one log line per this long for `SimulateUserActivity` calls; some
/// programs send one every thirty seconds.
const ACTIVITY_LOG_EVERY: Duration = Duration::from_secs(600);

/// The three steps' times for one power source, in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Timing {
    /// Minutes of idle before the screensaver.
    screen: u64,
    /// Minutes after the screensaver before locking.
    lock_after: u64,
    /// Minutes after locking (or the last input at the lock) before the
    /// display is turned off; 0 keeps it on.
    dpms_after: u64,
}

impl Timing {
    fn from_minutes(m: [u32; 3]) -> Self {
        Self {
            screen: u64::from(m[0]),
            lock_after: u64::from(m[1]),
            dpms_after: u64::from(m[2]),
        }
    }
}

/// Where the power comes from. A machine without a battery is always on AC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Power {
    Ac,
    Battery,
}

impl Power {
    fn word(self) -> &'static str {
        match self {
            Power::Ac => "on AC",
            Power::Battery => "on battery",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Settings {
    ac: Timing,
    battery: Timing,
    /// Deprecated compatibility input; never used to terminate a locker.
    lock_timeout: u64,
    /// `[idle] honor_app_inhibit`: programs may pause the ladder over D-Bus.
    honor_apps: bool,
    /// `[studio] screensaver` (0.61): the animated screensaver also while
    /// studio mode or the real-time shield is on. False (the default): a
    /// plain blank instead (see [`studio_blanks`]).
    studio_saver: bool,
}

impl Settings {
    fn timing(&self, power: Power) -> Timing {
        match power {
            Power::Ac => self.ac,
            Power::Battery => self.battery,
        }
    }
}

/// `/sys/class/power_supply`; tests point `NIRUIDLE_POWER_SUPPLY` at a
/// folder of their own.
fn power_supply_root() -> std::path::PathBuf {
    std::env::var_os("NIRUIDLE_POWER_SUPPLY")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/sys/class/power_supply".into())
}

/// Battery when the computer has a system battery and no mains or USB
/// supply is online. Batteries of devices (`scope=Device`: a wireless mouse
/// or headset) are not the computer's; without a battery it is AC.
fn power_in(base: &std::path::Path) -> Power {
    let Ok(entries) = std::fs::read_dir(base) else {
        return Power::Ac;
    };
    let (mut battery, mut online) = (false, false);
    for entry in entries.flatten() {
        let path = entry.path();
        let read = |name: &str| {
            std::fs::read_to_string(path.join(name))
                .map(|v| v.trim().to_string())
                .unwrap_or_default()
        };
        if read("scope").eq_ignore_ascii_case("device") {
            continue;
        }
        match read("type").as_str() {
            "Mains" | "USB" => online |= read("online") == "1",
            "Battery" => battery = true,
            _ => {}
        }
    }
    if battery && !online {
        Power::Battery
    } else {
        Power::Ac
    }
}

/// Seconds in one configured minute: 60, or `NIRUIDLE_TEST_MINUTE` (1 to
/// 60) so the Xvfb tests can run the whole ladder in seconds.
fn minute() -> u64 {
    static MINUTE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MINUTE.get_or_init(|| {
        std::env::var("NIRUIDLE_TEST_MINUTE")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| (1..=60).contains(n))
            .unwrap_or(60)
    })
}

/// Power supply uevents, only when the kernel drops the other subsystems
/// before they reach us (udev's filtered broadcast): an unfiltered socket
/// would wake the ladder for every device event, and the five-second look
/// during the ladder (one minute before it) picks a change up anyway.
fn power_events() -> Option<nirux_ipc::uevent::UeventSocket> {
    let socket = nirux_ipc::uevent::UeventSocket::open(&["power_supply"])?;
    (socket.source() == nirux_ipc::uevent::Source::UdevFiltered).then_some(socket)
}

/// How often the proximity lock asks the phone. Each check pages it once.
const PROXIMITY_POLL: Duration = Duration::from_secs(10);

/// `[idle] proximity_device` (empty: off) and `proximity_lock_after` seconds.
fn load_proximity() -> (String, u64) {
    let idle = shared_idle_settings().unwrap_or_default().safe();
    (idle.proximity_device, u64::from(idle.proximity_lock_after))
}

/// Check the configured phone in the background, so a five second page never
/// holds up the idle ladder. The results arrive on the returned channel.
fn start_proximity(
    device: std::sync::Arc<(std::sync::Mutex<String>, std::sync::Condvar)>,
) -> std::sync::mpsc::Receiver<proximity::Presence> {
    let (tx, rx) = std::sync::mpsc::channel();
    // Tests (tests/idle-proximity.sh) stand in for the phone with a file that
    // says near, away or unknown; it is read every second instead of paging.
    let fake = std::env::var_os("NIRUIDLE_TEST_PROXIMITY").map(std::path::PathBuf::from);
    thread::spawn(move || loop {
        let (lock, changed) = &*device;
        let address = {
            // Off: sleep until a reload names a device, not on a timer.
            let Ok(guard) = lock.lock() else { return };
            let Ok(guard) = changed.wait_while(guard, |d| d.is_empty()) else {
                return;
            };
            guard.clone()
        };
        let presence = match &fake {
            None => proximity::probe(&address),
            Some(path) => match std::fs::read_to_string(path).unwrap_or_default().trim() {
                "near" => proximity::Presence::Near,
                "away" => proximity::Presence::Away,
                _ => proximity::Presence::Unknown("test".into()),
            },
        };
        if tx.send(presence).is_err() {
            return;
        }
        thread::sleep(if fake.is_some() {
            Duration::from_secs(1)
        } else {
            PROXIMITY_POLL
        });
    });
    rx
}

fn config_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("niruui/screensaver.toml")
}

fn read_u64(value: &toml::Value, key: &str) -> Option<u64> {
    value
        .get(key)?
        .as_integer()
        .filter(|n| *n >= 0)
        .map(|n| n as u64)
}

fn load_settings() -> Settings {
    let defaults = crate::config::IdleConfig::default();
    let mut s = Settings {
        ac: Timing::from_minutes(defaults.ac_minutes()),
        battery: Timing::from_minutes(defaults.battery_minutes()),
        lock_timeout: 0,
        honor_apps: true,
        studio_saver: shared_studio_saver(),
    };
    // The shared NIRU config owns these values. The old
    // ~/.config/niruui/screensaver.toml is read only for values the shared
    // file does not set, so an older installation keeps its timings without
    // silently overriding the documented `[idle]` section.
    let shared = shared_idle_settings();
    if let Some(idle) = &shared {
        s.ac = Timing::from_minutes(idle.ac_minutes());
        s.battery = Timing::from_minutes(idle.battery_minutes());
        s.honor_apps = idle.honor_app_inhibit;
    }
    let Ok(text) = std::fs::read_to_string(config_path()) else {
        return s;
    };
    let Ok(v) = text.parse::<toml::Value>() else {
        eprintln!(
            "niruidle: {} is not valid TOML; using defaults",
            config_path().display()
        );
        return s;
    };
    // The shared file wins: only fill a value the shared file did not set.
    // The old file has no battery times: the battery keeps its defaults,
    // never longer than these.
    if shared.is_none() {
        if let Some(n) = read_u64(&v, "idle_minutes") {
            s.ac.screen = n;
        }
        if let Some(n) = read_u64(&v, "lock_after_minutes") {
            s.ac.lock_after = n;
        }
        if let Some(n) = read_u64(&v, "dpms_off_minutes") {
            s.ac.dpms_after = n;
        }
        s.battery = Timing {
            screen: s.battery.screen.min(s.ac.screen.max(1)),
            lock_after: s.battery.lock_after.min(s.ac.lock_after),
            dpms_after: s.battery.dpms_after.min(s.ac.dpms_after),
        };
    }
    if let Some(n) = read_u64(&v, "lock_timeout_minutes") {
        s.lock_timeout = n;
    }
    s
}

/// The shared config's modification time, used to reload timers in place.
fn shared_config_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(crate::config::directory().join("config.toml"))
        .ok()?
        .modified()
        .ok()
}

/// The `[idle]` section of the shared config, already clamped to safe values.
/// A broken shared file must not stop the idle daemon: the defaults already in
/// `Settings` stay in place.
fn shared_idle_settings() -> Option<crate::config::IdleConfig> {
    let found = crate::config::IdleConfig::defaults_from_shared_file();
    if found.is_none() {
        eprintln!("niruidle: no [idle] section in the shared config; using defaults");
    }
    found
}

/// `[studio] screensaver` from the shared config (false when it is not set
/// or the file cannot be read: studio's default).
fn shared_studio_saver() -> bool {
    std::fs::read_to_string(crate::config::directory().join("config.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Value>().ok())
        .and_then(|v| v.get("studio")?.get("screensaver")?.as_bool())
        .unwrap_or(false)
}

/// The real-time shield's state file for this display, as NIRUWM's
/// `shield.rs` names it (`niruwm-shield-_0.state` in `XDG_RUNTIME_DIR`,
/// or `NIRUWM_SHIELD_STATE`). It exists while the session's shield is
/// applied, by studio mode or by hand (`niructl studio shield apply`), so
/// that also keeps the screensaver off. `nirudaw perf-gate --shield` uses
/// a private state file (its own processes only) and is not seen here: the
/// perf tools warn instead when NIRUSCREENSAVER runs beside them.
fn shield_state_path() -> std::path::PathBuf {
    if let Some(p) = std::env::var_os("NIRUWM_SHIELD_STATE").filter(|v| !v.is_empty()) {
        return p.into();
    }
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let name: String = display
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("niruwm-shield-{name}.state"))
}

/// Whether studio mode (`_NIRUWM_STUDIO` is "on") or the real-time shield
/// is on in this session.
fn studio_active(
    conn: &RustConnection,
    root: Window,
    studio: Atom,
    shield: &std::path::Path,
) -> bool {
    let on = studio != 0
        && conn
            .get_property(false, root, studio, AtomEnum::ANY, 0, 16)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| studio_switch_on(&r.value));
    on || shield.exists()
}

fn studio_switch_on(value: &[u8]) -> bool {
    String::from_utf8_lossy(value).trim() == "on"
}

/// Whether the screensaver step is a plain blank instead of NIRUSCREENSAVER:
/// while studio mode or the shield is on, unless `[studio] screensaver =
/// true`. An animated screensaver raised DAW tails during recording (studio,
/// 2027-01: 2-5 missed blocks at 128 frames for NIRUDAW, 14-24 xruns for
/// REAPER, none without it); a dark screen costs nothing.
fn studio_blanks(studio: bool, studio_saver: bool) -> bool {
    studio && !studio_saver
}

/// First program in PATH that exists.
fn first_available(candidates: &[String]) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |path: &std::path::Path| {
        path.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    };
    candidates
        .iter()
        .find(|c| {
            if c.contains('/') {
                executable(std::path::Path::new(c))
            } else {
                std::env::var("PATH")
                    .map(|p| {
                        p.split(':')
                            .any(|d| executable(&std::path::Path::new(d).join(c)))
                    })
                    .unwrap_or(false)
            }
        })
        .cloned()
}

fn lockers() -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    // Honour the session's selected prefix in PATH, then the ordinary user
    // installation, before trying a compatible X11 fallback locker.
    vec![
        "nirulock".into(),
        format!("{home}/.local/bin/nirulock"),
        "slock".into(),
    ]
}

/// The environment variable that tells NIRUSCREENSAVER and NIRULOCK when
/// the last real input was (Unix seconds), for their "AFK 17 MIN": the X
/// server's own idle time can be reset by programs and by `niructl lock`.
const LAST_INPUT_ENV: &str = "NIRU_LAST_INPUT";

/// Retain ownership so completed children are reaped and PID reuse is harmless.
fn spawn(program: &str, last_input: u64) -> Option<Child> {
    Command::new(program)
        .env(LAST_INPUT_ENV, last_input.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| eprintln!("niruidle: cannot start {program}: {e}"))
        .ok()
}

/// The idle lock: NIRULOCK must not start its pause music for it. The reason
/// is passed in the environment, which an older NIRULOCK and slock ignore,
/// instead of `--reason`, which an older NIRULOCK would refuse.
fn spawn_locker(program: &str, last_input: u64) -> Option<Child> {
    Command::new(program)
        .env("NIRULOCK_REASON", "idle")
        .env(LAST_INPUT_ENV, last_input.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| eprintln!("niruidle: cannot start {program}: {e}"))
        .ok()
}

fn stop_saver(child: &mut Option<Child>) {
    if let Some(mut child) = child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn reap(child: &mut Option<Child>) -> Option<std::process::ExitStatus> {
    let status = child.as_mut()?.try_wait().ok()??;
    *child = None;
    Some(status)
}

/// The lock window named by `_NIRU_LOCK_READY`, if it is still alive.
///
/// NIRULOCK may be started by NIRUWM's shortcut or by another session helper,
/// not only by this daemon. Treating only our own child as "locked" made the
/// idle ladder try to cover an already locked screen every five seconds, which
/// spawned short-lived helpers and, on some sessions, left visible zombies
/// between reaps. The root property is the suite-wide readiness contract.
fn lock_ready_window(c: &RustConnection, root: Window, atoms: &nirux_ipc::Atoms) -> Option<Window> {
    let window = atoms
        .read_window(c, root, nirux_ipc::prop::LOCK_READY)
        .ok()??;
    c.get_window_attributes(window).ok()?.reply().ok()?;
    Some(window)
}

/// The display on or off, through the DPMS extension itself (what `xset
/// dpms force` does, without starting a process each time): DPMS is enabled
/// first, since a disabled DPMS ignores a forced level.
fn set_display(conn: &RustConnection, on: bool) {
    let _ = conn.dpms_enable();
    let _ = conn.dpms_force_level(if on { DPMSMode::ON } else { DPMSMode::OFF });
    let _ = conn.flush();
}

fn inhibit_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/state")
        });
    base.join("niruui/inhibit")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Explicit expiry in the shared state file; `0` means until turned off.
#[cfg(test)]
fn inhibit_active_from(path: &std::path::Path, now: u64) -> bool {
    inhibit_until_from(path, now).is_some()
}

/// The keep-awake switch's expiry while it holds (`0`: until turned off).
fn inhibit_until_from(path: &std::path::Path, now: u64) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    let until = text.trim().parse::<u64>().ok()?;
    (until == 0 || until > now).then_some(until)
}

/// The root property that says who holds the ladder, for NIRUBAR and
/// `niructl idle status`. Not in the nirux-ipc registry (yet): interned
/// by name like `_NIRUX_FRUGAL_PICOM`. One line per holder:
/// `file<TAB>until` (the keep-awake switch, `0` without expiry),
/// `session<TAB>holder` (`_NIRU_IDLE_INHIBIT`, e.g. studio) and
/// `app<TAB>cookie<TAB>on|ignored<TAB>app<TAB>reason` for each program
/// request (none with `honor_app_inhibit = false`). Absent when nothing
/// holds; written only when it changes.
const HOLDERS: &str = "_NIRUIDLE_HOLDERS";

fn holders_text(file: Option<u64>, session: Option<&str>, apps: &[String]) -> String {
    let mut lines = Vec::new();
    if let Some(until) = file {
        lines.push(format!("file\t{until}"));
    }
    if let Some(holder) = session {
        lines.push(format!("session\t{}", holder.replace(['\t', '\n'], " ")));
    }
    lines.extend(apps.iter().map(|a| format!("app\t{a}")));
    lines.join("\n")
}

/// Session-scoped inhibition: `_NIRU_IDLE_INHIBIT` on the root window with
/// any text (the holder, e.g. `studio`). Unlike the state file it vanishes
/// with the X server, so it can never outlive the session that set it.
/// The holder text (e.g. `studio`) while it holds.
fn session_inhibit_holder(conn: &RustConnection, root: Window, atom: Atom) -> Option<String> {
    if atom == 0 {
        return None;
    }
    let reply = conn
        .get_property(false, root, atom, AtomEnum::ANY, 0, 64)
        .ok()?
        .reply()
        .ok()?;
    session_inhibit_value(&reply.value)
        .then(|| String::from_utf8_lossy(&reply.value).trim().to_string())
}

fn session_inhibit_value(value: &[u8]) -> bool {
    !String::from_utf8_lossy(value).trim().is_empty()
}

/// Write (or with no text, remove) the root property that lists the programs
/// holding a request, one `app<TAB>reason` line each.
fn publish_app_inhibitors(conn: &RustConnection, root: Window, atom: Atom, utf8: Atom, text: &str) {
    if atom == 0 {
        return;
    }
    if text.is_empty() {
        let _ = conn.delete_property(root, atom);
    } else if utf8 != 0 {
        let _ = conn.change_property8(PropMode::REPLACE, root, atom, utf8, text.as_bytes());
    }
    let _ = conn.flush();
}

/// Keep the X server's own blanking and DPMS timers at zero.
///
/// NIRUIDLE owns the ladder (screensaver, lock, display off). The server's
/// defaults (blank and DPMS off after 600 s) turned the display off after ten
/// minutes, before the screensaver and long before the lock, so a user coming
/// back found a dark but unlocked screen. `niructl idle off` and other tools
/// may restore `xset s default`, so this is checked every tick; it costs two
/// round trips and changes nothing when the timers are already zero. DPMS
/// stays enabled, so `dpms force off` after the lock still works.
fn keep_x_timers_off(conn: &RustConnection) {
    if let Some(saver) = conn.get_screen_saver().ok().and_then(|c| c.reply().ok()) {
        if saver.timeout != 0 {
            let _ = conn.set_screen_saver(
                0,
                saver.interval as i16,
                Blanking::from(u8::from(saver.prefer_blanking)),
                Exposures::from(u8::from(saver.allow_exposures)),
            );
        }
    }
    if let Some(t) = conn.dpms_get_timeouts().ok().and_then(|c| c.reply().ok()) {
        if t.standby_timeout != 0 || t.suspend_timeout != 0 || t.off_timeout != 0 {
            let _ = conn.dpms_set_timeouts(0, 0, 0);
        }
    }
    let _ = conn.flush();
}

/// `xset s default +dpms`: the server's own screen saver settings and DPMS
/// enabled again, after a file inhibition (`niructl idle on`) switched them off.
fn restore_saver(conn: &RustConnection) {
    let _ = conn.set_screen_saver(-1, -1, Blanking::DEFAULT, Exposures::DEFAULT);
    let _ = conn.dpms_enable();
    let _ = conn.flush();
}

/// How long to sleep before the next look: until the next step of the
/// ladder is due (so it starts on time instead of up to a tick late), at
/// most `limit`, and never less than a quarter second.
fn next_wake(idle: u64, steps: &[Option<u64>], limit: Duration) -> Duration {
    steps
        .iter()
        .flatten()
        .filter(|at| **at > idle)
        .map(|at| Duration::from_secs(at - idle))
        .min()
        .map_or(limit, |d| d.min(limit))
        .max(Duration::from_millis(250))
}

/// How long the input thread sleeps after an event before it drains the
/// queue: a moving mouse sends up to a thousand events a second, and the
/// clock only needs to know that one came.
const INPUT_BATCH: Duration = Duration::from_millis(250);

/// The time of the last real input, kept by a thread on its own X connection.
///
/// Raw XInput 2 events reach the root window whatever holds a grab (the
/// screensaver and the locker grab the keyboard and pointer), and only input
/// devices produce them, the XTEST devices included, so `xdotool` and remote
/// desktop input still count as activity.
#[derive(Clone)]
struct InputClock {
    start: Instant,
    /// Milliseconds after `start` of the last input or [`InputClock::touch`].
    last_ms: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
}

impl InputClock {
    /// Start the thread. `None` when the X server has no XInput 2.1 or the
    /// selection fails; the caller then uses the MIT-SCREEN-SAVER idle time.
    ///
    /// One clock per process: a restarted idle ladder (NIRU-SESSIOND) gets
    /// the running one, so input never wakes two threads.
    fn start() -> Option<Self> {
        static RUNNING: std::sync::Mutex<Option<InputClock>> = std::sync::Mutex::new(None);
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(clock) = running.as_ref().filter(|c| c.alive.load(Ordering::Relaxed)) {
            return Some(clock.clone());
        }
        let clock = Self::spawn()?;
        *running = Some(clock.clone());
        Some(clock)
    }

    fn spawn() -> Option<Self> {
        let (conn, screen_num) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[screen_num].root;
        conn.extension_information(xinput::X11_EXTENSION_NAME)
            .ok()
            .flatten()?;
        let version = conn.xinput_xi_query_version(2, 2).ok()?.reply().ok()?;
        if (version.major_version, version.minor_version) < (2, 1) {
            return None;
        }
        let mask = xinput::XIEventMask::RAW_KEY_PRESS
            | xinput::XIEventMask::RAW_BUTTON_PRESS
            | xinput::XIEventMask::RAW_MOTION
            | xinput::XIEventMask::RAW_TOUCH_BEGIN;
        conn.xinput_xi_select_events(
            root,
            &[xinput::EventMask {
                deviceid: xinput::Device::ALL_MASTER.into(),
                mask: vec![mask],
            }],
        )
        .ok()?
        .check()
        .ok()?;
        let clock = InputClock {
            start: Instant::now(),
            last_ms: Arc::new(AtomicU64::new(0)),
            alive: Arc::new(AtomicBool::new(true)),
        };
        let (start, last, alive) = (clock.start, clock.last_ms.clone(), clock.alive.clone());
        let spawned = thread::Builder::new().name("input-clock".into()).spawn(move || {
            let is_input = |e: &Event| {
                matches!(
                    e,
                    Event::XinputRawKeyPress(_)
                        | Event::XinputRawButtonPress(_)
                        | Event::XinputRawMotion(_)
                        | Event::XinputRawTouchBegin(_)
                )
            };
            loop {
                match conn.wait_for_event() {
                    Ok(e) if is_input(&e) => {
                        last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                        thread::sleep(INPUT_BATCH);
                        while let Ok(Some(e)) = conn.poll_for_event() {
                            if is_input(&e) {
                                last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("niruidle: input clock lost its X connection ({e}); using the X idle time");
                        alive.store(false, Ordering::Relaxed);
                        return;
                    }
                }
            }
        });
        spawned.ok()?;
        Some(clock)
    }

    /// Count now as activity: niruidle's own resets (an inhibition, an unlock,
    /// a program's `SimulateUserActivity`) restart this clock as well.
    fn touch(&self) {
        self.last_ms
            .store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// Seconds since the last input, or `None` once the thread has stopped.
    fn idle(&self) -> Option<u64> {
        if !self.alive.load(Ordering::Relaxed) {
            return None;
        }
        let now = self.start.elapsed().as_millis() as u64;
        Some(now.saturating_sub(self.last_ms.load(Ordering::Relaxed)) / 1000)
    }
}

/// The idle time the ladder runs on. The X server's clock counts input
/// before niruidle started, so the larger of the two is right: after start
/// they agree until a program resets the X clock, which is then ignored.
fn ladder_idle(input: Option<u64>, x: Option<u64>) -> u64 {
    match input {
        Some(i) => i.max(x.unwrap_or(0)),
        None => x.unwrap_or(0),
    }
}

/// Seconds since the last input, ignoring the X clock reset that
/// `niructl lock` makes before it starts the locker: one poll of grace when
/// the X clock was just reset without input, so niruidle neither starts the
/// screensaver over a lock in progress nor a second locker. Only one: a
/// program that resets the X clock every few seconds cannot hold the ladder.
fn just_reset(input_idle: u64, x_idle: Option<u64>) -> bool {
    x_idle.is_some_and(|x| x < POLL.as_secs() + 1 && input_idle > x + POLL.as_secs())
}

fn idle_seconds(conn: &x11rb::rust_connection::RustConnection, root: Window) -> Option<u64> {
    let info = conn.screensaver_query_info(root).ok()?.reply().ok()?;
    Some(u64::from(info.ms_since_user_input) / 1000)
}

/// Seconds of idle at which the screensaver step is due.
fn screen_seconds(t: &Timing) -> u64 {
    t.screen.saturating_mul(minute())
}

/// Seconds of idle at which the lock step is due.
fn lock_seconds(t: &Timing) -> u64 {
    t.screen
        .saturating_add(t.lock_after)
        .saturating_mul(minute())
}

/// Seconds the display stays on at the lock: counted from the later of
/// the lock's start and the last input (`locked_for` and `idle` seconds
/// ago), so a lock by hand gets the same delay as the idle lock, and
/// someone typing at the prompt is not left in the dark. `None` while not
/// locked or with `dpms_off_after_lock = 0`; `Some(0)` when it is due.
fn display_off_in(t: &Timing, idle: u64, locked_for: Option<u64>) -> Option<u64> {
    let locked_for = locked_for?;
    if t.dpms_after == 0 {
        return None;
    }
    let after = t.dpms_after.saturating_mul(minute());
    Some(after.saturating_sub(locked_for.min(idle)))
}

/// Whether the display should go off now (see [`display_off_in`]).
fn wants_display_off(t: &Timing, idle: u64, locked_for: Option<u64>) -> bool {
    display_off_in(t, idle, locked_for) == Some(0)
}

/// Whether an inhibition that starts lights a display that went dark:
/// `niructl idle off` and the session's holders (studio, presenting) do; a
/// program's request does not while locked (a video starting in a
/// background tab must not light up a locked screen).
fn inhibition_wakes_display(by_file: bool, by_session: bool, locked: bool) -> bool {
    by_file || by_session || !locked
}

/// Whether an inhibition holds the whole ladder (no screensaver, no lock, no
/// display-off) this tick. `niructl idle on` (the file) and the session's
/// holders (studio, presenting) always do. A program's request (a browser's
/// video wake lock, a call, mpv) only while the session is unlocked: it keeps
/// the screen on and unlocked for the person watching, but behind a lock
/// (ours or another locker's) nobody is watching, so the display goes dark
/// after `dpms_off_after_lock` as usual (a Helium tab holding a video wake
/// lock since login used to keep a locked screen lit for good).
fn inhibition_holds_ladder(by_file: bool, by_session: bool, by_apps: bool, locked: bool) -> bool {
    by_file || by_session || (by_apps && !locked)
}

/// Whether a program's `SimulateUserActivity` counts as activity: only while
/// unlocked, for the same reason as [`inhibition_holds_ladder`]. Behind the
/// lock it would restart the display-off delay (and reset the X screensaver,
/// which lights a dark display) for nobody.
fn program_activity_counts(locked: bool) -> bool {
    !locked
}

/// Whether the screensaver step should be up at `idle` seconds.
///
/// It runs from `screensaver_timeout` until the lock. With
/// `lock_after_screensaver = 0` the lock comes at the same moment, so there is
/// no screensaver period at all: the lock screen is what covers the display.
/// Without a locker the screensaver stays, so the screen is still covered.
fn wants_saver(s: &Timing, idle: u64, locked: bool, has_locker: bool) -> bool {
    !locked && s.screen > 0 && idle >= screen_seconds(s) && (!has_locker || idle < lock_seconds(s))
}

/// Whether the lock step is due. `lock_after_screensaver = 0` locks at
/// `screensaver_timeout`, as documented; it never means "do not lock".
fn wants_lock(s: &Timing, idle: u64, locked: bool, has_locker: bool) -> bool {
    !locked && has_locker && s.screen > 0 && idle >= lock_seconds(s)
}

/// "screen after 15 min, lock 5 min later, display off 5 min after that
/// (on AC; on battery 15/2/2)".
fn describe(s: &Settings, power: Power) -> String {
    let t = s.timing(power);
    let other = match power {
        Power::Ac => ("on battery", s.battery),
        Power::Battery => ("on AC", s.ac),
    };
    format!(
        "screen after {} min, lock {} min later, display off {} min after that ({}; {} {}/{}/{})",
        t.screen,
        t.lock_after,
        t.dpms_after,
        power.word(),
        other.0,
        other.1.screen,
        other.1.lock_after,
        other.1.dpms_after
    )
}

/// The last real input in Unix seconds, for the screensaver's and the
/// lock's AFK time.
fn last_input(clock: Option<&InputClock>, conn: &RustConnection, root: Window) -> u64 {
    let idle = ladder_idle(clock.and_then(InputClock::idle), idle_seconds(conn, root));
    now_secs().saturating_sub(idle)
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    if arg == "--version" {
        println!("NIRUIDLE {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if arg == "--config" {
        let settings = load_settings();
        let power = power_in(&power_supply_root());
        let (ac, battery) = (settings.ac, settings.battery);
        println!(
            "screensaver after {} min\nlock {} min later\ndisplay off {} min after locking\n\
             on battery: screensaver after {} min, lock {} min later, display off {} min after locking\n\
             now: {}\nprograms may pause the ladder: {}\n\
             legacy lock_timeout_minutes: {} (ignored; never terminate a locker)",
            ac.screen,
            ac.lock_after,
            ac.dpms_after,
            battery.screen,
            battery.lock_after,
            battery.dpms_after,
            power.word(),
            if settings.honor_apps { "yes" } else { "no" },
            settings.lock_timeout
        );
        return;
    }
    std::process::exit(daemon());
}

/// The idle ladder until the X server goes away; the status for the process.
///
/// NIRU-SESSIOND runs this on a thread of its own (see its `idle` task), so
/// it returns instead of ending the process.
pub fn daemon() -> i32 {
    let mut settings = load_settings();
    let (conn, screen_num) = match x11rb::connect(None) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("niruidle: cannot connect to X11: {e}");
            return 1;
        }
    };
    let root = conn.setup().roots[screen_num].root;
    if conn
        .extension_information(x11rb::protocol::screensaver::X11_EXTENSION_NAME)
        .ok()
        .flatten()
        .is_none()
    {
        eprintln!("niruidle: the X server has no MIT-SCREEN-SAVER extension");
        return 1;
    }

    let locker = first_available(&lockers());
    let saver = first_available(&["niruscreensaver".to_string()]);

    let power_root = power_supply_root();
    let mut power = power_in(&power_root);
    let mut config_stamp = shared_config_stamp();
    // The NIRUX registry (lock readiness, idle inhibition), interned once.
    let atoms = match nirux_ipc::Atoms::new(&conn) {
        Ok(atoms) => atoms,
        Err(e) => {
            eprintln!("niruidle: cannot intern the NIRUX atoms: {e}");
            return 1;
        }
    };

    eprintln!(
        "niruidle: {}{}{}",
        describe(&settings, power),
        if saver.is_none() {
            " (no niruscreensaver: blanking)"
        } else {
            ""
        },
        if locker.is_none() {
            " (no locker found)"
        } else {
            ""
        },
    );

    let mut saver_child = None;
    let mut locker_child = None;
    let mut blanked = false;
    let mut display_off = false;
    // The idle time when niruidle turned the display off: less idle since
    // then means input.
    let mut dark_at_idle = 0u64;
    // When the session was first seen locked (our locker or another one).
    let mut locked_since: Option<Instant> = None;
    let mut retry_lock_at = Instant::now();
    let inhibit = inhibit_path();
    let mut inhibited = false;
    // Whether the state file (`niructl idle`, which also turned the X saver
    // and DPMS off) took part, so its end restores them; the session
    // property alone changed neither.
    let mut file_inhibited = false;
    use nirux_ipc::prop;
    let session_inhibit = atoms.get(prop::IDLE_INHIBIT);
    // 0.61: studio mode (or the shield) swaps the screensaver for a blank.
    let studio_atom = atoms.get(prop::STUDIO);
    let shield_state = shield_state_path();
    let naps = [session_inhibit, studio_atom];
    let mut studio_was = false;
    // `_NIRU_IDLE_INHIBIT` (niructl studio, presenting) is a root property:
    // its change wakes the loop instead of a five-second look.
    let _ = conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    );
    // Tell `niructl studio` that this daemon honours the session property.
    let utf8 = atoms.utf8();
    let _ = atoms.write_text(
        &conn,
        root,
        prop::IDLE_FEATURES,
        "session-inhibit app-inhibit holders",
    );
    let _ = conn.flush();
    let mut external_locked = false;
    // Whether program requests are held while locked, so the ladder runs
    // past them (logged once per change).
    let mut apps_ignored_locked = false;
    // Programs that asked the screensaver to wait (org.freedesktop.ScreenSaver).
    // `_NIRUIDLE_APP_INHIBIT` on the root lists them for `niructl idle status`;
    // like the session property it vanishes with the X server.
    let app_inhibit_atom = atoms.get(prop::IDLE_APP_INHIBIT);
    let _ = conn.delete_property(root, app_inhibit_atom);
    let holders_atom = conn
        .intern_atom(false, HOLDERS.as_bytes())
        .ok()
        .and_then(|c| c.reply().ok())
        .map_or(0, |r| r.atom);
    let _ = conn.delete_property(root, holders_atom);
    let mut holders_published = String::new();
    // The shared config (timings) and the `niructl idle` state file.
    let mut folders = vec![crate::config::directory()];
    folders.extend(inhibit.parent().map(std::path::Path::to_path_buf));
    let mut wake = Wake::new(folders);
    wake.power = power_events();
    let start_bus = || {
        let handle = idle_bus::start();
        idle_bus::lock(&handle).wake = wake.write_end();
        handle
    };
    let mut bus = settings.honor_apps.then(start_bus);
    if !settings.honor_apps {
        eprintln!("niruidle: [idle] honor_app_inhibit = false: requests from programs are ignored");
    }
    let mut published = (0u64, settings.honor_apps);
    let (prox_device, mut prox_after) = load_proximity();
    if !prox_device.is_empty() {
        eprintln!("niruidle: proximity lock: {prox_device}, locks {prox_after}s after it leaves");
    }
    let prox_shared = std::sync::Arc::new((
        std::sync::Mutex::new(prox_device),
        std::sync::Condvar::new(),
    ));
    let clock = InputClock::start();
    if clock.is_some() {
        eprintln!("niruidle: idle time from real input (XInput 2); programs cannot reset it");
    } else {
        eprintln!("niruidle: no XInput 2.1: idle time from the X server, which programs can reset");
    }
    let mut graced = false;
    let mut pointer_at: Option<(i16, i16)> = None;
    let mut last_activity_log: Option<Instant> = None;
    let prox_results = start_proximity(prox_shared.clone());
    let mut prox_tracker = proximity::Tracker::default();
    let mut prox_last: Option<proximity::Presence> = None;

    loop {
        // `niructl timing set` writes the shared file. Pick the new values up
        // without a logout, without a signal and without polling the content:
        // one metadata stat per five-second tick is effectively free.
        let stamp = shared_config_stamp();
        if stamp != config_stamp {
            settings = load_settings();
            config_stamp = stamp;
            eprintln!(
                "niruidle: timing reloaded: {}{}",
                describe(&settings, power),
                if settings.honor_apps {
                    ""
                } else {
                    "; requests from programs are ignored"
                }
            );
            if settings.honor_apps && bus.is_none() {
                bus = Some(start_bus());
            }
            let (device, after) = load_proximity();
            prox_after = after;
            if let Ok(mut current) = prox_shared.0.lock() {
                if *current != device {
                    eprintln!(
                        "niruidle: proximity lock: {}",
                        if device.is_empty() {
                            "off".to_string()
                        } else {
                            format!("{device}, locks {after}s after it leaves")
                        }
                    );
                    *current = device;
                    prox_shared.1.notify_all();
                    prox_tracker = proximity::Tracker::default();
                    prox_last = None;
                }
            }
        }
        // The power source, every look: a few small sysfs reads. Plugging
        // in or out takes effect at once, also mid-ladder: the steps below
        // compare the idle time with the new source's times, so a step
        // whose new time has passed comes now, and one that moved later
        // simply waits (nothing already shown is taken back).
        let now_power = power_in(&power_root);
        if now_power != power {
            power = now_power;
            eprintln!("niruidle: power: {}", describe(&settings, power));
        }
        let timing = settings.timing(power);
        let screen_at = screen_seconds(&timing);
        // Requests from programs, as one snapshot per tick: the bus thread
        // answers calls at once, the ladder looks at the table here.
        let mut apps: Option<(usize, String)> = None;
        // Every program request, ignored ones too, for `_NIRUIDLE_HOLDERS`.
        let mut app_detail: Vec<String> = Vec::new();
        if let Some(handle) = &bus {
            let mut shared = idle_bus::lock(handle);
            shared.saver_active = saver_child.is_some() || blanked || locker_child.is_some();
            // Last tick's lock state: a program's activity report counts
            // only while unlocked.
            let locked_before = locker_child.is_some() || external_locked;
            if std::mem::take(&mut shared.activity) && program_activity_counts(locked_before) {
                let _ = conn.force_screen_saver(ScreenSaver::RESET);
                if let Some(c) = &clock {
                    c.touch();
                }
                if last_activity_log.map_or(true, |t: Instant| t.elapsed() >= ACTIVITY_LOG_EVERY) {
                    eprintln!("niruidle: a program reported user activity (SimulateUserActivity)");
                    last_activity_log = Some(Instant::now());
                }
            }
            // An ignored request (`niructl idle ignore`) is listed but
            // holds nothing.
            if settings.honor_apps && shared.inhibitors.active() > 0 {
                apps = Some((shared.inhibitors.active(), shared.inhibitors.summary()));
            }
            if settings.honor_apps {
                app_detail = shared.inhibitors.detail();
            }
            if (shared.generation, settings.honor_apps) != published {
                published = (shared.generation, settings.honor_apps);
                let text = apps.as_ref().map(|(_, t)| t.as_str()).unwrap_or("");
                drop(shared);
                publish_app_inhibitors(&conn, root, app_inhibit_atom, utf8, text);
            }
        }
        // The proximity lock comes before every inhibition: a video playing or
        // `niructl idle off` keeps the screen awake for the person in front
        // of it, not for an empty chair. It also runs before the locker is
        // reaped, so checks made while the session was locked count as
        // locked even when the unlock happened since.
        while let Ok(presence) = prox_results.try_recv() {
            if prox_last.as_ref() != Some(&presence) {
                eprintln!(
                    "niruidle: proximity: {}",
                    match &presence {
                        proximity::Presence::Near => "phone in reach".to_string(),
                        proximity::Presence::Away => "phone out of reach".to_string(),
                        proximity::Presence::Unknown(why) => format!("cannot check ({why})"),
                    }
                );
                prox_last = Some(presence.clone());
            }
            let locked_now =
                locker_child.is_some() || lock_ready_window(&conn, root, &atoms).is_some();
            match prox_tracker.update(
                presence,
                Instant::now(),
                locked_now,
                Duration::from_secs(prox_after),
            ) {
                proximity::Action::Lock => {
                    if let Some(l) = &locker {
                        stop_saver(&mut saver_child);
                        eprintln!("niruidle: phone out of reach for {prox_after}s: lock");
                        let since = last_input(clock.as_ref(), &conn, root);
                        locker_child = spawn_locker(l, since);
                        retry_lock_at = Instant::now() + POLL;
                    }
                }
                proximity::Action::Wake => {
                    eprintln!("niruidle: phone back: screen on for the password prompt");
                    if display_off {
                        set_display(&conn, true);
                        display_off = false;
                    }
                    let _ = conn.force_screen_saver(ScreenSaver::RESET);
                    let _ = conn.flush();
                    if let Some(c) = &clock {
                        c.touch();
                    }
                }
                proximity::Action::Nothing => {}
            }
        }
        keep_x_timers_off(&conn);
        reap(&mut saver_child);
        if let Some(status) = reap(&mut locker_child) {
            if status.success() {
                let _ = conn.force_screen_saver(ScreenSaver::RESET);
                let _ = conn.flush();
                if let Some(c) = &clock {
                    c.touch();
                }
            } else {
                eprintln!("niruidle: locker exited unsuccessfully: {status}");
                retry_lock_at = Instant::now() + POLL;
            }
        }
        // Explicit inhibition state, never a guessed process id. While it is
        // active, reset the X idle clock so no saver or locker fires, and undo
        // any display-off state niruidle itself set.
        let file_until = inhibit_until_from(&inhibit, now_secs());
        let by_file = file_until.is_some();
        let session_holder = session_inhibit_holder(&conn, root, session_inhibit);
        let by_session = !by_file && session_holder.is_some();
        let holders = holders_text(file_until, session_holder.as_deref(), &app_detail);
        if holders != holders_published && holders_atom != 0 {
            publish_app_inhibitors(&conn, root, holders_atom, utf8, &holders);
            holders_published = holders;
        }
        let by_apps = apps.is_some();
        // Locked (our locker or another program's lock window): only looked
        // up when something inhibits, the ladder below looks again anyway.
        let locked_now = (by_file || by_session || by_apps)
            && (locker_child.is_some() || lock_ready_window(&conn, root, &atoms).is_some());
        let apps_behind_lock =
            by_apps && !inhibition_holds_ladder(by_file, by_session, by_apps, locked_now);
        if apps_behind_lock != apps_ignored_locked {
            apps_ignored_locked = apps_behind_lock;
            if apps_behind_lock {
                eprintln!(
                    "niruidle: locked: program requests do not keep the display on; the ladder runs"
                );
            }
        }
        if inhibition_holds_ladder(by_file, by_session, by_apps, locked_now) {
            file_inhibited |= by_file;
            // The ladder below is skipped, so notice an unlock here: the
            // activity check above relies on this state.
            if external_locked && !locked_now {
                external_locked = false;
                eprintln!("niruidle: external lock cleared");
            }
            if !inhibited {
                let source = if by_file {
                    String::new()
                } else if by_session {
                    " (session)".to_string()
                } else {
                    let n = apps.as_ref().map(|(n, _)| *n).unwrap_or(0);
                    format!(" ({n} program request{})", if n == 1 { "" } else { "s" })
                };
                eprintln!("niruidle: idle inhibition on{source}");
                stop_saver(&mut saver_child);
                // A program's request does not wake a display that went dark
                // behind the lock: a video starting in a background tab must
                // not light up a locked screen.
                if display_off && inhibition_wakes_display(by_file, by_session, locked_now) {
                    eprintln!("niruidle: idle inhibition: display on");
                    set_display(&conn, true);
                    display_off = false;
                }
                inhibited = true;
            }
            let _ = conn.force_screen_saver(ScreenSaver::RESET);
            let _ = conn.flush();
            if let Some(c) = &clock {
                c.touch();
            }
            nap(&wake, &conn, naps, POLL);
            continue;
        }
        if inhibited {
            // Program requests behind the lock: logged above instead.
            if !apps_behind_lock {
                eprintln!("niruidle: idle inhibition off");
            }
            if file_inhibited {
                restore_saver(&conn);
            }
            inhibited = false;
            file_inhibited = false;
        }

        // XTEST pointer motion (xdotool, remote desktops) makes no raw
        // motion event on every server, so a pointer that moved since the
        // last poll counts as input too. A program cannot fake this without
        // moving the pointer, which is input.
        if let Some(p) = conn.query_pointer(root).ok().and_then(|c| c.reply().ok()) {
            let at = (p.root_x, p.root_y);
            if pointer_at.is_some_and(|last| last != at) {
                if let Some(c) = &clock {
                    c.touch();
                }
            }
            pointer_at = Some(at);
        }
        let x_idle = idle_seconds(&conn, root);
        let input_idle = clock.as_ref().and_then(InputClock::idle);
        let idle = ladder_idle(input_idle, x_idle);
        // One poll of grace after an X clock reset without input (see
        // `just_reset`), then the ladder goes on whatever resets the X clock.
        let hold = !graced && input_idle.is_some() && just_reset(idle, x_idle);
        graced = hold;
        if hold && idle >= screen_at.max(1) {
            nap(&wake, &conn, naps, POLL);
            continue;
        }
        let external_lock = lock_ready_window(&conn, root, &atoms);
        if external_lock.is_some() != external_locked {
            external_locked = external_lock.is_some();
            if external_locked {
                eprintln!("niruidle: external lock active; pausing the idle ladder");
            } else {
                eprintln!("niruidle: external lock cleared");
            }
        }
        if external_locked {
            stop_saver(&mut saver_child);
        }
        let locked = locker_child.is_some() || external_locked;
        // How long the session has been locked, whoever locked it.
        if !locked {
            locked_since = None;
        } else if locked_since.is_none() {
            locked_since = Some(Instant::now());
        }
        let locked_for = locked_since.map(|t| t.elapsed().as_secs());

        // Any activity below the first step resets the whole ladder.
        if idle < screen_at.max(1) {
            stop_saver(&mut saver_child);
        }
        // Input since the display went dark (the X server lights it again
        // by itself): count it as on, so the next display-off is timed
        // from this input. Locked, the display goes dark again once the
        // lock screen is left alone for `dpms_off_after_lock`.
        if display_off && idle < dark_at_idle {
            eprintln!("niruidle: input: display on");
            set_display(&conn, true);
            display_off = false;
            blanked = false;
        }

        // 0.61: studio mode or the shield: no animated screensaver. One
        // already up goes, and the screen is blanked in its place.
        let studio = studio_active(&conn, root, studio_atom, &shield_state);
        let studio_blank = studio_blanks(studio, settings.studio_saver);
        if studio != studio_was {
            studio_was = studio;
            eprintln!(
                "niruidle: studio mode {}",
                match (studio, studio_blank) {
                    (true, true) => "on: a plain blank instead of the screensaver",
                    (true, false) => "on: the screensaver as usual ([studio] screensaver = true)",
                    (false, _) => "off: the screensaver as usual",
                }
            );
        }
        if studio_blank && saver_child.is_some() {
            stop_saver(&mut saver_child);
            eprintln!("niruidle: studio mode: screensaver stopped, blank");
            set_display(&conn, false);
            blanked = true;
            display_off = true;
            dark_at_idle = idle;
        }

        // 1. Screensaver.
        let since = now_secs().saturating_sub(idle);
        if saver_child.is_none() && !blanked && wants_saver(&timing, idle, locked, locker.is_some())
        {
            match saver.as_ref().filter(|_| !studio_blank) {
                Some(s) => {
                    eprintln!("niruidle: idle {idle}s: screensaver");
                    saver_child = spawn(s, since);
                }
                None => {
                    eprintln!("niruidle: idle {idle}s: blank");
                    set_display(&conn, false);
                    blanked = true;
                    display_off = true;
                    dark_at_idle = idle;
                }
            }
        }

        // Track a nonblocking child, never a timeout wrapper. Input activity
        // cannot mark a still-running locker as unlocked or spawn another one.
        if wants_lock(&timing, idle, locked, locker.is_some()) && Instant::now() >= retry_lock_at {
            stop_saver(&mut saver_child);
            if let Some(l) = &locker {
                eprintln!("niruidle: idle {idle}s: lock");
                locker_child = spawn_locker(l, since);
                retry_lock_at = Instant::now() + POLL;
            }
        }

        // 3. Display off, only while locked: an unlocked machine going dark
        //    would be a surprise.
        if !display_off && wants_display_off(&timing, idle, locked_for) {
            eprintln!(
                "niruidle: idle {idle}s, locked {}s: display off",
                locked_for.unwrap_or(0)
            );
            set_display(&conn, false);
            display_off = true;
            dark_at_idle = idle;
        }

        let saver_due =
            (saver_child.is_none() && !blanked && !locked && screen_at > 0).then_some(screen_at);
        let lock_due =
            (!locked && locker.is_some() && timing.screen > 0).then(|| lock_seconds(&timing));
        let off_due = if display_off {
            None
        } else {
            display_off_in(&timing, idle, locked_for).map(|left| idle.saturating_add(left))
        };
        // Once the ladder has started, or while something else is going on,
        // look every POLL as before; until then sleep until the first step
        // is due (input only makes it later).
        let ladder_running = idle >= screen_at.max(1)
            || saver_child.is_some()
            || blanked
            || locker_child.is_some()
            || display_off
            || external_locked
            || prox_shared.0.lock().is_ok_and(|d| !d.is_empty());
        let limit = if ladder_running { POLL } else { IDLE_MAX };
        nap(
            &wake,
            &conn,
            naps,
            next_wake(idle, &[saver_due, lock_due, off_due], limit),
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_loop_wakes_when_the_next_step_is_due() {
        use super::{next_wake, POLL};
        use std::time::Duration;
        // Two seconds before the screensaver: wake then, not a tick later.
        assert_eq!(
            next_wake(58, &[Some(60), Some(120), None], POLL),
            Duration::from_secs(2)
        );
        // Steps far away or already passed: one ordinary tick.
        assert_eq!(next_wake(10, &[Some(600), None], POLL), POLL);
        assert_eq!(next_wake(700, &[Some(600), None], POLL), POLL);
        assert_eq!(next_wake(0, &[None, None, None], POLL), POLL);
        // Never a busy loop.
        assert_eq!(next_wake(59, &[Some(59)], POLL), POLL);
        assert!(next_wake(59, &[Some(60)], POLL) >= Duration::from_millis(250));
    }

    #[test]
    fn before_the_ladder_the_loop_sleeps_until_the_first_step() {
        use super::{next_wake, IDLE_MAX};
        use std::time::Duration;
        // Fifteen minutes to the screensaver: one look a minute at most.
        assert_eq!(next_wake(0, &[Some(900), Some(1800)], IDLE_MAX), IDLE_MAX);
        // The last stretch is slept in one go, to the second.
        assert_eq!(
            next_wake(870, &[Some(900), Some(1800)], IDLE_MAX),
            Duration::from_secs(30)
        );
    }

    use super::*;

    #[test]
    fn a_program_resetting_the_x_clock_does_not_reset_the_ladder() {
        // A browser called XResetScreenSaver: X says 3 s, real input 400 s ago.
        assert_eq!(ladder_idle(Some(400), Some(3)), 400);
        // Input before niruidle started is only known to the X server.
        assert_eq!(ladder_idle(Some(10), Some(900)), 900);
        // Without XInput 2 the X clock is all there is.
        assert_eq!(ladder_idle(None, Some(42)), 42);
        assert_eq!(ladder_idle(None, None), 0);
    }

    #[test]
    fn only_a_fresh_x_reset_without_input_gets_grace() {
        assert!(just_reset(400, Some(2)));
        // Real input: both clocks agree.
        assert!(!just_reset(2, Some(2)));
        // An older reset is not fresh.
        assert!(!just_reset(400, Some(30)));
        assert!(!just_reset(400, None));
    }

    fn timing(screen: u64, lock_after: u64) -> Timing {
        Timing {
            screen,
            lock_after,
            dpms_after: 15,
        }
    }

    /// The shipped defaults, as `load_settings` builds them without a file.
    fn defaults() -> Settings {
        let d = crate::config::IdleConfig::default();
        Settings {
            ac: Timing::from_minutes(d.ac_minutes()),
            battery: Timing::from_minutes(d.battery_minutes()),
            lock_timeout: 0,
            honor_apps: true,
            studio_saver: false,
        }
    }

    /// What the ladder shows at `idle` seconds: the saver, the lock (or
    /// still locked) and whether the display is dark, given how long it
    /// has been locked.
    fn ladder(t: &Timing, idle: u64, locked_for: Option<u64>) -> (bool, bool, bool) {
        let locked = locked_for.is_some();
        (
            wants_saver(t, idle, locked, true),
            locked || wants_lock(t, idle, locked, true),
            wants_display_off(t, idle, locked_for),
        )
    }

    #[test]
    fn the_defaults_are_15_5_5_on_ac_and_15_2_2_on_battery() {
        let s = defaults();
        assert_eq!(
            s.timing(Power::Ac),
            Timing {
                screen: 15,
                lock_after: 5,
                dpms_after: 5
            }
        );
        assert_eq!(
            s.timing(Power::Battery),
            Timing {
                screen: 15,
                lock_after: 2,
                dpms_after: 2
            }
        );
    }

    #[test]
    fn on_ac_the_chain_is_saver_at_15_lock_at_20_dark_5_min_later() {
        let ac = defaults().timing(Power::Ac);
        assert_eq!(ladder(&ac, 899, None), (false, false, false));
        assert_eq!(ladder(&ac, 900, None), (true, false, false));
        assert_eq!(ladder(&ac, 1199, None), (true, false, false));
        assert_eq!(ladder(&ac, 1200, None), (false, true, false));
        // Locked at 1200 s of idle: dark 300 s later.
        assert_eq!(ladder(&ac, 1499, Some(299)), (false, true, false));
        assert_eq!(ladder(&ac, 1500, Some(300)), (false, true, true));
        assert_eq!(display_off_in(&ac, 1300, Some(100)), Some(200));
    }

    #[test]
    fn on_battery_the_lock_and_the_dark_come_after_2_min_each() {
        let bat = defaults().timing(Power::Battery);
        assert_eq!(ladder(&bat, 900, None), (true, false, false));
        assert_eq!(ladder(&bat, 1019, None), (true, false, false));
        assert_eq!(ladder(&bat, 1020, None), (false, true, false));
        assert_eq!(ladder(&bat, 1139, Some(119)), (false, true, false));
        assert_eq!(ladder(&bat, 1140, Some(120)), (false, true, true));
    }

    #[test]
    fn switching_power_mid_chain_advances_a_step_already_due() {
        let s = defaults();
        let (ac, bat) = (s.timing(Power::Ac), s.timing(Power::Battery));
        // The screensaver has been up 4 min on AC: no lock yet...
        assert_eq!(ladder(&ac, 1140, None), (true, false, false));
        // ...unplugged: the battery's 2 min have passed, so the lock is due now.
        assert_eq!(ladder(&bat, 1140, None), (false, true, false));
        // Unplugged 1 min into the screensaver: the lock 1 min later.
        assert!(!wants_lock(&bat, 960, false, true));
        assert!(wants_lock(&bat, 1020, false, true));
        // Locked 3 min on AC, display still on; unplugged: dark at once.
        assert!(!wants_display_off(&ac, 1380, Some(180)));
        assert!(wants_display_off(&bat, 1380, Some(180)));
        // Plugged in again while the battery's lock is up: the lock stays
        // (a lock is never taken back) and the dark waits for AC's 5 min.
        assert_eq!(ladder(&ac, 1100, Some(80)), (false, true, false));
        assert_eq!(display_off_in(&ac, 1100, Some(80)), Some(220));
        // Plugged in while the screensaver shows: it stays until AC's lock.
        assert_eq!(ladder(&ac, 1000, None), (true, false, false));
    }

    #[test]
    fn a_lock_by_hand_gets_the_same_delay_before_the_dark() {
        let s = defaults();
        let (ac, bat) = (s.timing(Power::Ac), s.timing(Power::Battery));
        // Super+L: idle and locked time start together.
        assert!(!wants_display_off(&ac, 299, Some(299)));
        assert!(wants_display_off(&ac, 300, Some(300)));
        assert!(!wants_display_off(&bat, 119, Some(119)));
        assert!(wants_display_off(&bat, 120, Some(120)));
        // Input at the lock screen (someone starts typing) restarts the wait.
        assert!(!wants_display_off(&bat, 30, Some(600)));
        assert_eq!(display_off_in(&bat, 30, Some(600)), Some(90));
        // Not locked: never dark.
        assert!(!wants_display_off(&bat, 100_000, None));
        // dpms_off_after_lock = 0 keeps it on.
        let on = Timing {
            dpms_after: 0,
            ..ac
        };
        assert_eq!(display_off_in(&on, 100_000, Some(100_000)), None);
    }

    #[test]
    fn inhibitions_keep_their_rules_about_a_dark_lock() {
        // A program's request (video, call) does not light a locked display;
        // studio, presenting and `niructl idle off` do; unlocked, any does.
        assert!(!inhibition_wakes_display(false, false, true));
        assert!(inhibition_wakes_display(false, true, true));
        assert!(inhibition_wakes_display(true, false, true));
        assert!(inhibition_wakes_display(false, false, false));
    }

    #[test]
    fn a_program_request_holds_the_ladder_only_while_unlocked() {
        // Unlocked: a playing video keeps the screensaver and lock away.
        assert!(inhibition_holds_ladder(false, false, true, false));
        // Locked (by hand or by the ladder): it no longer keeps the display on.
        assert!(!inhibition_holds_ladder(false, false, true, true));
        // `niructl idle on`, studio and presenting hold everything, locked too.
        assert!(inhibition_holds_ladder(true, false, false, true));
        assert!(inhibition_holds_ladder(false, true, false, true));
        assert!(inhibition_holds_ladder(true, false, true, true));
        assert!(inhibition_holds_ladder(false, true, true, true));
        // Nothing asked: nothing held.
        assert!(!inhibition_holds_ladder(false, false, false, false));
        assert!(!inhibition_holds_ladder(false, false, false, true));
        assert!(program_activity_counts(false));
        assert!(!program_activity_counts(true));
    }

    #[test]
    fn a_lock_by_hand_with_a_video_wake_lock_still_goes_dark() {
        // othala, 2026-12: Super+L with a Helium video wake lock held since
        // login; the display must go off 5 minutes after the lock (AC).
        let t = defaults().timing(Power::Ac);
        let locked = true;
        assert!(!inhibition_holds_ladder(false, false, true, locked));
        // The ladder then runs: idle and locked time start at the lock.
        assert_eq!(ladder(&t, 0, Some(0)), (false, true, false));
        assert_eq!(ladder(&t, 299, Some(299)), (false, true, false));
        assert_eq!(ladder(&t, 300, Some(300)), (false, true, true));
        // 19 minutes AFK: long dark.
        assert!(wants_display_off(&t, 19 * 60, Some(19 * 60)));
        // And the request does not light the dark display again.
        assert!(!inhibition_wakes_display(false, false, locked));
    }

    #[test]
    fn the_power_source_comes_from_sysfs() {
        let dir = std::env::temp_dir().join(format!("niruidle-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let supply = |name: &str, files: &[(&str, &str)]| {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                std::fs::write(d.join(f), format!("{v}\n")).unwrap();
            }
        };
        // No folder, or nothing in it: a desktop, AC.
        assert_eq!(power_in(&dir), Power::Ac);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(power_in(&dir), Power::Ac);
        // A wireless mouse's battery is not the computer's.
        supply(
            "hidpp_battery_0",
            &[("type", "Battery"), ("scope", "Device")],
        );
        assert_eq!(power_in(&dir), Power::Ac);
        supply("BAT0", &[("type", "Battery")]);
        supply("AC", &[("type", "Mains"), ("online", "1")]);
        assert_eq!(power_in(&dir), Power::Ac);
        supply("AC", &[("type", "Mains"), ("online", "0")]);
        assert_eq!(power_in(&dir), Power::Battery);
        // USB-C power counts as AC.
        supply("ucsi-source-psy-1", &[("type", "USB"), ("online", "1")]);
        assert_eq!(power_in(&dir), Power::Ac);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lock_after_zero_locks_together_with_the_screensaver() {
        let s = timing(5, 0);
        // Before the timeout: nothing.
        assert!(!wants_saver(&s, 299, false, true));
        assert!(!wants_lock(&s, 299, false, true));
        // At the timeout: the lock, and no separate screensaver.
        assert!(wants_lock(&s, 300, false, true));
        assert!(!wants_saver(&s, 300, false, true));
        // Once locked, neither step starts again.
        assert!(!wants_lock(&s, 900, true, true));
        assert!(!wants_saver(&s, 900, true, true));
    }

    #[test]
    fn lock_after_minutes_shows_the_screensaver_first() {
        let s = timing(5, 2);
        assert!(wants_saver(&s, 300, false, true));
        assert!(!wants_lock(&s, 300, false, true));
        assert!(wants_saver(&s, 419, false, true));
        assert!(wants_lock(&s, 420, false, true));
        assert!(!wants_saver(&s, 420, false, true));
    }

    #[test]
    fn without_a_locker_the_screensaver_stays_up() {
        let s = timing(5, 0);
        assert!(!wants_lock(&s, 300, false, false));
        assert!(wants_saver(&s, 300, false, false));
        assert!(wants_saver(&s, 3600, false, false));
    }

    #[test]
    fn the_idle_lock_tells_nirulock_it_is_not_manual() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("niruidle-reason-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("reason");
        let locker = dir.join("nirulock");
        std::fs::write(
            &locker,
            format!(
                "#!/bin/sh\nprintf '%s %s' \"$NIRULOCK_REASON\" \"$NIRU_LAST_INPUT\" > '{}'\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&locker, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = spawn_locker(locker.to_str().unwrap(), 1_765_000_000).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "idle 1765000000");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saver_is_waited_and_cannot_leave_a_zombie() {
        let mut child = Some(Command::new("sleep").arg("60").spawn().unwrap());
        let pid = child.as_ref().unwrap().id();
        stop_saver(&mut child);
        assert!(child.is_none());
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        stop_saver(&mut child); // No fake PID/sentinel is ever sent a signal.
    }

    #[test]
    fn only_explicit_unexpired_inhibition_is_active() {
        let dir = std::env::temp_dir().join(format!("niruidle-inhibit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("inhibit");
        assert!(!inhibit_active_from(&path, 100));
        assert_eq!(inhibit_until_from(&path, 100), None);
        std::fs::write(&path, "300\n").unwrap();
        assert_eq!(inhibit_until_from(&path, 100), Some(300));
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "0\n").unwrap();
        assert!(inhibit_active_from(&path, 100));
        std::fs::write(&path, "200\n").unwrap();
        assert!(inhibit_active_from(&path, 100));
        assert!(!inhibit_active_from(&path, 200));
        std::fs::write(&path, "garbage\n").unwrap();
        assert!(!inhibit_active_from(&path, 100));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_holders_property_names_each_holder_on_its_own_line() {
        assert_eq!(holders_text(None, None, &[]), "");
        assert_eq!(
            holders_text(
                Some(0),
                Some("studio"),
                &["5\ton\tHelium\tVideo Wake Lock".into(), "6\tignored\tmpv\tvideo".into()],
            ),
            "file\t0\nsession\tstudio\napp\t5\ton\tHelium\tVideo Wake Lock\napp\t6\tignored\tmpv\tvideo"
        );
        assert_eq!(holders_text(None, Some("a\tb"), &[]), "session\ta b");
    }

    #[test]
    fn studio_mode_swaps_the_screensaver_for_a_blank() {
        use super::{studio_blanks, studio_switch_on};
        // Studio mode or the shield on: a blank, unless asked for the saver.
        assert!(studio_blanks(true, false));
        assert!(!studio_blanks(true, true));
        // Off: the screensaver as usual, whatever the key says.
        assert!(!studio_blanks(false, false));
        assert!(!studio_blanks(false, true));
        // `_NIRUWM_STUDIO`: only "on" is on (NIRUWM publishes "off").
        assert!(studio_switch_on(b"on"));
        assert!(studio_switch_on(b"on\n"));
        assert!(!studio_switch_on(b"off"));
        assert!(!studio_switch_on(b""));
    }

    #[test]
    fn the_shield_state_file_has_niruwms_name() {
        // Same name as `shield::state_name` (":0" -> "niruwm-shield-_0.state").
        let p = super::shield_state_path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if std::env::var_os("NIRUWM_SHIELD_STATE").is_none() {
            assert!(
                name.starts_with("niruwm-shield-") && name.ends_with(".state"),
                "{name}"
            );
            assert!(!name.contains(':'), "{name}");
        }
    }

    #[test]
    fn any_holder_text_is_a_session_inhibition() {
        assert!(session_inhibit_value(b"studio"));
        assert!(!session_inhibit_value(b""));
        assert!(!session_inhibit_value(b"  "));
    }

    #[test]
    fn completed_child_status_is_reaped_once() {
        let mut child = Some(Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap());
        let end = Instant::now() + Duration::from_secs(2);
        let status = loop {
            if let Some(status) = reap(&mut child) {
                break status;
            }
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.code(), Some(7));
        assert!(child.is_none());
        assert!(reap(&mut child).is_none());
    }
}
