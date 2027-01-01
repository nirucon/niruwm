//! 0.60 real-time shielding: while studio mode is on, desktop programs
//! step aside for the audio programs (`[studio] shield`, on by default).
//!
//! What it does, and why this way:
//! - NIRUX starts programs as plain children of NIRUWM, so most desktop
//!   programs (Thunderbird, terminals, the launcher's programs) share the
//!   login's session scope (`session-N.scope`) with NIRUDAW and REAPER.
//!   That scope belongs to root: a user cannot move processes out of it or
//!   give them their own cgroup weight. So every desktop program of this
//!   user is lowered one by one, thread by thread: nice 10 (`NICE`), and
//!   its CPU affinity leaves out the reserved audio core (the core NIRUDAW
//!   runs its audio thread on, with its SMT siblings; `reserved_cpus`).
//!   Both are plain system calls on the user's own processes, so it works
//!   the same without systemd (Void).
//! - Programs that systemd starts for the user (Helium and other browsers
//!   put themselves in `app.slice`, timers run in `background.slice`) are
//!   also lowered by cgroup v2 CPU weight: those slices get `WEIGHT` (20
//!   instead of 100) with `systemctl --user set-property --runtime`, so
//!   PipeWire and WirePlumber in `session.slice` win against them. The
//!   user manager only delegates cpu, memory and pids: the IO weight and
//!   cpusets (`AllowedCPUs`) cannot be used, which is why the audio core
//!   is kept free with affinity instead.
//! - Left alone: PipeWire, WirePlumber, JACK, NIRUDAW, REAPER, Wine and
//!   bridged plugins, other DAWs and NIRUX's instruments (`EXEMPT` and
//!   `[studio] shield_exempt`), every program with a real-time thread
//!   (which is how any JACK or PipeWire client looks once it plays), every
//!   program someone already gave a negative nice, the X server and NIRUWM.
//!   Real-time threads never depend on nice or CPU weight; what shielding
//!   buys them is a quiet audio core (no desktop thread on it or on its
//!   SMT sibling, so caches and the core's execution units are theirs) and
//!   the audio programs' normal threads (disk streaming, plugin windows,
//!   the DAW's user interface) winning against the desktop.
//! - Everything is recorded in a state file in `XDG_RUNTIME_DIR` (per
//!   display) before it is changed, thread by thread with the value before
//!   and the value set, and put back exactly when studio mode turns off,
//!   the session ends, or a session daemon starts and finds a state file
//!   while studio mode is off (after a crash). A value someone changed
//!   meanwhile is left as it is. A program a shielded one started later
//!   (a new browser tab process) inherited the shielded values; it is
//!   recorded with its parent's original values, so it is put back too. An
//!   audio program started from a shielded terminal gets its own values
//!   back at the next sweep (and NIRUDAW at once, from `MARKER`).
//! - The session daemon sweeps every few seconds while studio mode is on,
//!   so programs started later are lowered as well. A sweep only reads
//!   `/proc/PID/stat` of the processes it has not seen.
//!
//! The paths and the system calls go through `Env` and `Sys`, so the tests
//! run on a fake `/proc` and a fake cgroup tree in a temporary folder.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The nice value desktop programs get.
pub const NICE: i32 = 10;
/// The CPU weight of the user's app and background slices (systemd's
/// default is 100).
pub const WEIGHT: u32 = 20;
/// The user manager's slices that are lowered.
pub const SLICES: &[&str] = &["app.slice", "background.slice"];

/// Process names (`comm`, or the program file's name) shielding never
/// touches. A `*` at either end matches anything; any case.
pub const EXEMPT: &[&str] = &[
    // The sound system.
    "pipewire*",
    "wireplumber",
    "jackd*",
    "jackdbus",
    "a2jmidid",
    "pulseaudio",
    "easyeffects",
    "rtkit-daemon",
    // DAWs, their plugin bridges, Wine.
    "nirudaw*",
    "reaper*",
    "*.exe",
    "wine*",
    "yabridge*",
    "carla*",
    "ardour*",
    "bitwig*",
    "zrythm*",
    "qtractor",
    "renoise",
    "lmms",
    "ml-studio*",
    "hydrogen",
    "guitarix*",
    // NIRUX instruments and controllers.
    "nirurig*",
    "nirusvartsynth*",
    "nirubass*",
    "nirudrums*",
    "nirutrigger*",
    "nirunanok2*",
    "niruxtouch*",
    // The session itself.
    "xorg",
    "x",
    "xwayland",
    "niruwm",
    "niructl",
    "systemd",
    "(sd-pam)",
    "dbus-daemon",
    "dbus-broker*",
];

/// Written while shielding is on, for NIRUDAW: a NIRUDAW started from a
/// shielded program (a terminal, the launcher) would read the shielded
/// affinity as the machine's CPUs. `desktop=` is the affinity desktop
/// programs get, `nice=` their nice value.
pub const MARKER: &str = "nirux-shield";

// ── Paths ────────────────────────────────────────────────────────────────

/// Where things are: the real system, or a test's folder.
#[derive(Clone, Debug)]
pub struct Env {
    pub proc: PathBuf,
    /// `/sys/devices/system/cpu`.
    pub cpu: PathBuf,
    /// The user manager's cgroup (`.../user@UID.service`); None without
    /// systemd.
    pub user_cgroup: Option<PathBuf>,
    pub state: PathBuf,
    /// `MARKER` (None: not written).
    pub marker: Option<PathBuf>,
    pub uid: u32,
    /// This process: never touched, nor its parent.
    pub me: u32,
    /// Tests: only processes below this one (`NIRUWM_SHIELD_ONLY_UNDER`).
    /// The user manager's slices are then left alone unless
    /// `NIRUWM_SHIELD_SLICES=1`.
    pub only_under: Option<u32>,
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// The state file name for a display (":0" -> "niruwm-shield-_0.state").
pub fn state_name(display: &str) -> String {
    let name: String = display
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("niruwm-shield-{name}.state")
}

impl Env {
    /// This machine, for the session on `display`.
    pub fn system(display: &str) -> Env {
        // SAFETY: plain queries without arguments.
        let uid = unsafe { libc::getuid() };
        let me = std::process::id();
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let only_under = var("NIRUWM_SHIELD_ONLY_UNDER").and_then(|v| v.trim().parse().ok());
        let slices_too = var("NIRUWM_SHIELD_SLICES").as_deref() == Some("1");
        let user_cgroup = match var("NIRUWM_SHIELD_CGROUP") {
            Some(dir) => Some(PathBuf::from(dir)),
            None if only_under.is_some() && !slices_too => None,
            None => {
                let dir = PathBuf::from(format!(
                    "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service"
                ));
                let cpu = std::fs::read_to_string(dir.join("cgroup.controllers"))
                    .unwrap_or_default()
                    .split_whitespace()
                    .any(|c| c == "cpu");
                (cpu && Path::new("/run/systemd/system").is_dir()).then_some(dir)
            }
        };
        let state = var("NIRUWM_SHIELD_STATE")
            .map(PathBuf::from)
            .unwrap_or_else(|| runtime_dir().join(state_name(display)));
        let marker = if only_under.is_some() {
            None
        } else {
            Some(runtime_dir().join(MARKER))
        };
        Env {
            proc: PathBuf::from("/proc"),
            cpu: PathBuf::from("/sys/devices/system/cpu"),
            user_cgroup,
            state,
            marker,
            uid,
            me,
            only_under,
        }
    }

    /// Whether the fake cgroup tree of the tests is used (weights are
    /// written to its files instead of through systemctl).
    fn fake_cgroup() -> bool {
        std::env::var_os("NIRUWM_SHIELD_CGROUP").is_some()
    }
}

// ── System calls ─────────────────────────────────────────────────────────

/// What shielding changes; the real one makes system calls, tests record.
pub trait Sys {
    fn set_nice(&mut self, tid: u32, nice: i32) -> bool;
    fn set_affinity(&mut self, tid: u32, cpus: &[usize]) -> bool;
    /// The slice's configured CPU weight ("" when not set).
    fn slice_weight(&mut self, env: &Env, slice: &str) -> Option<String>;
    /// Set it ("" puts systemd's default back).
    fn set_slice_weight(&mut self, env: &Env, slice: &str, value: &str) -> bool;
}

/// The real system.
pub struct Real;

impl Sys for Real {
    fn set_nice(&mut self, tid: u32, nice: i32) -> bool {
        // SAFETY: setpriority on one thread id; no memory is passed.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, nice) == 0 }
    }

    fn set_affinity(&mut self, tid: u32, cpus: &[usize]) -> bool {
        if cpus.is_empty() {
            return false;
        }
        // SAFETY: a zeroed set filled with valid indices, passed with its
        // size.
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            for &c in cpus {
                if c < libc::CPU_SETSIZE as usize {
                    libc::CPU_SET(c, &mut set);
                }
            }
            libc::sched_setaffinity(
                tid as libc::pid_t,
                std::mem::size_of::<libc::cpu_set_t>(),
                &set,
            ) == 0
        }
    }

    fn slice_weight(&mut self, env: &Env, slice: &str) -> Option<String> {
        if Env::fake_cgroup() {
            let dir = env.user_cgroup.as_ref()?;
            return std::fs::read_to_string(dir.join(slice).join("cpu.weight"))
                .ok()
                .map(|s| s.trim().to_string());
        }
        // No runtime drop-in of our own kind yet: nothing set at run
        // time, which is what restoring "" gives back (and removes).
        if !dropin(env, slice).exists() {
            return Some(String::new());
        }
        let out = std::process::Command::new("systemctl")
            .args(["--user", "show", "-p", "CPUWeight", "--value", slice])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Some(if v.starts_with('[') || v == "18446744073709551615" {
            String::new()
        } else {
            v
        })
    }

    fn set_slice_weight(&mut self, env: &Env, slice: &str, value: &str) -> bool {
        if Env::fake_cgroup() {
            let Some(dir) = env.user_cgroup.as_ref() else {
                return false;
            };
            let v = if value.is_empty() { "100" } else { value };
            return std::fs::write(dir.join(slice).join("cpu.weight"), format!("{v}\n")).is_ok();
        }
        let ok = std::process::Command::new("systemctl")
            .args([
                "--user",
                "set-property",
                "--runtime",
                slice,
                &format!("CPUWeight={value}"),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok && value.is_empty() {
            // Back to nothing set: the drop-in systemctl wrote says only
            // "CPUWeight=", so it goes, and so do its folders when empty.
            let f = dropin(env, slice);
            let only_reset = read(&f).is_some_and(|t| {
                t.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('['))
                    .all(|l| l == "CPUWeight=")
            });
            if only_reset {
                let _ = std::fs::remove_file(&f);
                if let Some(d) = f.parent() {
                    let _ = std::fs::remove_dir(d);
                    if let Some(up) = d.parent() {
                        let _ = std::fs::remove_dir(up);
                    }
                }
            }
        }
        ok
    }
}

/// systemd's runtime drop-in for a slice's CPU weight
/// (`systemctl --user set-property --runtime`).
fn dropin(env: &Env, slice: &str) -> PathBuf {
    PathBuf::from(format!("/run/user/{}/systemd/user.control", env.uid))
        .join(format!("{slice}.d"))
        .join("50-CPUWeight.conf")
}

// ── CPU lists and the audio core ─────────────────────────────────────────

/// "0-3,8" -> [0, 1, 2, 3, 8].
pub fn parse_list(s: &str) -> Vec<usize> {
    let mut v = Vec::new();
    for part in s.trim().split(',') {
        let part = part.trim();
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                    if a <= b && b < 4096 {
                        v.extend(a..=b);
                    }
                }
            }
            None => {
                if let Ok(a) = part.parse() {
                    v.push(a);
                }
            }
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// [0, 1, 2, 3, 8] -> "0-3,8".
pub fn show_list(ids: &[usize]) -> String {
    let mut v = ids.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        out.push(if j > i {
            format!("{}-{}", v[i], v[j])
        } else {
            v[i].to_string()
        });
        i = j + 1;
    }
    out.join(",")
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

/// The online CPUs.
pub fn online(cpu: &Path) -> Vec<usize> {
    let v = read(&cpu.join("online"))
        .map(|s| parse_list(&s))
        .unwrap_or_default();
    if v.is_empty() {
        (0..std::thread::available_parallelism().map_or(1, |n| n.get())).collect()
    } else {
        v
    }
}

/// The CPUs kept free of desktop programs, and a line saying why when
/// there are none. `setting` is `[studio] shield_cpus`: "auto" picks the
/// core NIRUDAW gives its audio thread (NIRUDAW's `topo::Topo::plan`: of
/// the fast cores, the last-level cache group with the most of them, its
/// lowest core) with every SMT sibling, on a machine with 4 cores or more,
/// so the desktop keeps at least 3 CPUs.
pub fn reserved_cpus(cpu: &Path, setting: &str) -> (Vec<usize>, Option<String>) {
    let all = online(cpu);
    let listed = match crate::config::shield_cpus(setting) {
        Ok(v) => v,
        Err(e) => return (Vec::new(), Some(e)),
    };
    if let Some(v) = listed {
        if v.is_empty() {
            return (v, Some("audio core: off ([studio] shield_cpus)".into()));
        }
        let v: Vec<usize> = v.into_iter().filter(|c| all.contains(c)).collect();
        if all.len().saturating_sub(v.len()) < 2 {
            return (
                Vec::new(),
                Some("audio core: shield_cpus leaves the desktop too few CPUs; not kept".into()),
            );
        }
        return (v, None);
    }
    struct C {
        id: usize,
        core: usize,
        l3: usize,
        perf: u64,
    }
    let pcores = read(&cpu.parent().unwrap_or(cpu).join("cpu_core/cpus"))
        .map(|s| parse_list(&s))
        .filter(|p| !p.is_empty());
    let cpus: Vec<C> = all
        .iter()
        .map(|&id| {
            let d = cpu.join(format!("cpu{id}"));
            let first = |f: &str| {
                read(&d.join(f))
                    .map(|s| parse_list(&s))
                    .and_then(|l| l.into_iter().min())
            };
            let num = |f: &str| read(&d.join(f)).and_then(|s| s.trim().parse::<u64>().ok());
            let perf = match &pcores {
                Some(p) => {
                    if p.contains(&id) {
                        2
                    } else {
                        1
                    }
                }
                None => num("acpi_cppc/highest_perf")
                    .or_else(|| num("cpufreq/cpuinfo_max_freq"))
                    .unwrap_or(1),
            };
            C {
                id,
                core: first("topology/thread_siblings_list").unwrap_or(id),
                l3: first("cache/index3/shared_cpu_list").unwrap_or(0),
                perf,
            }
        })
        .collect();
    let mut cores: Vec<usize> = cpus.iter().map(|c| c.core).collect();
    cores.sort_unstable();
    cores.dedup();
    if cores.len() < 4 {
        return (
            Vec::new(),
            Some(format!(
                "audio core: not kept free on {} cores (the desktop needs them)",
                cores.len()
            )),
        );
    }
    let top = cpus.iter().map(|c| c.perf).max().unwrap_or(1).max(1);
    let fast: Vec<&C> = cpus.iter().filter(|c| c.perf * 100 >= top * 85).collect();
    let mut groups: Vec<usize> = fast.iter().map(|c| c.l3).collect();
    groups.sort_unstable();
    groups.dedup();
    let cores_in = |g: usize| {
        let mut v: Vec<usize> = fast.iter().filter(|c| c.l3 == g).map(|c| c.core).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let best = |g: usize| {
        fast.iter()
            .filter(|c| c.l3 == g)
            .map(|c| c.perf)
            .max()
            .unwrap_or(0)
    };
    let Some(group) = groups
        .iter()
        .copied()
        .max_by_key(|&g| (cores_in(g).len(), best(g), usize::MAX - g))
    else {
        return (Vec::new(), Some("audio core: no CPU found".into()));
    };
    let Some(&core) = cores_in(group).first() else {
        return (Vec::new(), Some("audio core: no CPU found".into()));
    };
    let v: Vec<usize> = cpus
        .iter()
        .filter(|c| c.core == core)
        .map(|c| c.id)
        .collect();
    if all.len().saturating_sub(v.len()) < 3 {
        return (
            Vec::new(),
            Some("audio core: not kept free (too few CPUs left)".into()),
        );
    }
    (v, None)
}

// ── /proc ────────────────────────────────────────────────────────────────

/// One thread's line of `/proc/PID/task/TID/stat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    pub state: char,
    pub ppid: u32,
    pub nice: i32,
    pub start: u64,
    /// SCHED_OTHER 0, FIFO 1, RR 2, BATCH 3, IDLE 5, DEADLINE 6.
    pub policy: u32,
}

pub fn parse_stat(text: &str) -> Option<Stat> {
    let rest = &text[text.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // Field N of proc(5) is f[N - 3].
    Some(Stat {
        state: f.first()?.chars().next()?,
        ppid: f.get(1)?.parse().ok()?,
        nice: f.get(16)?.parse().ok()?,
        start: f.get(19)?.parse().ok()?,
        policy: f.get(38).and_then(|v| v.parse().ok()).unwrap_or(0),
    })
}

fn stat_of(dir: &Path) -> Option<Stat> {
    parse_stat(&read(&dir.join("stat"))?)
}

fn uid_of(dir: &Path) -> Option<u32> {
    read(&dir.join("status"))?
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn mask_of(dir: &Path) -> Option<Vec<usize>> {
    let s = read(&dir.join("status"))?;
    let v = parse_list(
        s.lines()
            .find_map(|l| l.strip_prefix("Cpus_allowed_list:"))?,
    );
    (!v.is_empty()).then_some(v)
}

fn names_of(dir: &Path) -> (String, String) {
    let comm = read(&dir.join("comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let argv0 = std::fs::read(dir.join("cmdline"))
        .ok()
        .and_then(|b| {
            b.split(|c| *c == 0)
                .next()
                .map(|a| String::from_utf8_lossy(a).into_owned())
        })
        .map(|a| a.rsplit('/').next().unwrap_or("").to_string())
        .unwrap_or_default();
    (comm, argv0)
}

fn tids(dir: &Path) -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(dir.join("task"))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v
}

fn pids(proc: &Path) -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(proc)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v
}

/// Whether `name` matches one of `patterns` (any case; `*` at either end).
pub fn matches(name: &str, patterns: &[String]) -> bool {
    let n = name.to_ascii_lowercase();
    if n.is_empty() {
        return false;
    }
    patterns.iter().any(|p| {
        let p = p.trim().to_ascii_lowercase();
        match (p.strip_prefix('*'), p.strip_suffix('*')) {
            (Some(rest), _) if rest.ends_with('*') => {
                let mid = rest.trim_end_matches('*');
                !mid.is_empty() && n.contains(mid)
            }
            (Some(rest), _) => !rest.is_empty() && n.ends_with(rest),
            (None, Some(head)) => !head.is_empty() && n.starts_with(head),
            (None, None) => n == p,
        }
    })
}

// ── State ────────────────────────────────────────────────────────────────

/// One thread shielding changed: (before, set).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    pub tid: u32,
    pub nice: Option<(i32, i32)>,
    pub mask: Option<(Vec<usize>, Vec<usize>)>,
}

/// One shielded process: its values before (the main thread's, or its
/// shielded parent's for a process it started) and its threads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub start: u64,
    pub comm: String,
    pub nice: i32,
    pub mask: Vec<usize>,
    /// The affinity its threads were given (the process's own mask less
    /// the audio core; empty when the affinity was not changed).
    pub set_mask: Vec<usize>,
    pub threads: Vec<Thread>,
}

/// What shielding changed, in the state file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub nice: i32,
    pub reserved: Vec<usize>,
    /// (slice, configured weight before, set).
    pub slices: Vec<(String, String, String)>,
    pub procs: Vec<Proc>,
    pub notes: Vec<String>,
}

fn field(s: &str) -> String {
    s.chars()
        .map(|c| if c == '|' || c.is_control() { '_' } else { c })
        .collect()
}

fn opt_nice(v: &str) -> Option<i32> {
    v.parse().ok()
}

impl State {
    pub fn format(&self) -> String {
        let mut out = format!(
            "version=1\nnice={}\nreserved={}\n",
            self.nice,
            show_list(&self.reserved)
        );
        for (s, before, set) in &self.slices {
            out += &format!("slice={}|{}|{}\n", field(s), field(before), field(set));
        }
        for n in &self.notes {
            out += &format!("note={}\n", field(n));
        }
        for p in &self.procs {
            out += &format!(
                "proc={}|{}|{}|{}|{}|{}\n",
                p.pid,
                p.start,
                p.nice,
                show_list(&p.mask),
                show_list(&p.set_mask),
                field(&p.comm)
            );
            for t in &p.threads {
                let (nb, ns) = t.nice.map_or(("-".into(), "-".into()), |(a, b)| {
                    (a.to_string(), b.to_string())
                });
                let (mb, ms) = t.mask.as_ref().map_or(("-".into(), "-".into()), |(a, b)| {
                    (show_list(a), show_list(b))
                });
                out += &format!("thr={}|{}|{nb}|{ns}|{mb}|{ms}\n", p.pid, t.tid);
            }
        }
        out
    }

    pub fn parse(text: &str) -> Option<State> {
        let mut st = State::default();
        let mut version = false;
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let f: Vec<&str> = v.split('|').collect();
            match k {
                "version" => version = v == "1",
                "nice" => st.nice = v.parse().ok()?,
                "reserved" => st.reserved = parse_list(v),
                "note" => st.notes.push(v.to_string()),
                "slice" if f.len() == 3 => {
                    st.slices
                        .push((f[0].to_string(), f[1].to_string(), f[2].to_string()))
                }
                "proc" if f.len() == 6 => st.procs.push(Proc {
                    pid: f[0].parse().ok()?,
                    start: f[1].parse().ok()?,
                    nice: f[2].parse().ok()?,
                    mask: parse_list(f[3]),
                    set_mask: parse_list(f[4]),
                    comm: f[5].to_string(),
                    threads: Vec::new(),
                }),
                "thr" if f.len() == 6 => {
                    let pid: u32 = f[0].parse().ok()?;
                    let t = Thread {
                        tid: f[1].parse().ok()?,
                        nice: opt_nice(f[2]).zip(opt_nice(f[3])),
                        mask: (f[4] != "-" && f[5] != "-")
                            .then(|| (parse_list(f[4]), parse_list(f[5]))),
                    };
                    if let Some(p) = st.procs.iter_mut().rev().find(|p| p.pid == pid) {
                        p.threads.push(t);
                    }
                }
                _ => {}
            }
        }
        version.then_some(st)
    }

    pub fn load(path: &Path) -> Option<State> {
        State::parse(&read(path)?)
    }

    fn save(&self, env: &Env) -> std::io::Result<()> {
        let tmp = env.state.with_extension("tmp");
        std::fs::write(&tmp, self.format())?;
        std::fs::rename(&tmp, &env.state)
    }
}

/// Serialise the sweeps of a display (the session daemon, `niructl studio
/// on|off`).
pub fn lock(env: &Env) -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(env.state.with_extension("lock"))
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        // SAFETY: flock on a file descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Some(file);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

// ── Applying ─────────────────────────────────────────────────────────────

/// What a sweep does: the nice value, the audio core, the names to leave.
#[derive(Clone, Debug)]
pub struct Policy {
    pub nice: i32,
    pub reserved: Vec<usize>,
    pub exempt: Vec<String>,
    /// A line for `status` about the audio core when none is kept.
    pub cpu_note: Option<String>,
    /// RLIMIT_NICE of this session: a nice value is raised only when it
    /// can be lowered again (20 - before <= limit). Without the audio
    /// group's limits (nice -19) nothing is reniced.
    pub nice_limit: i32,
}

/// This process's RLIMIT_NICE (soft), 0 when unknown.
pub fn nice_limit() -> i32 {
    let mut r = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit fills the struct it is given.
    if unsafe { libc::getrlimit(libc::RLIMIT_NICE, &mut r) } != 0 {
        return 0;
    }
    if r.rlim_cur == libc::RLIM_INFINITY {
        40
    } else {
        r.rlim_cur.min(40) as i32
    }
}

impl Policy {
    pub fn new(env: &Env, cpus: &str, extra: &[String]) -> Policy {
        let (reserved, cpu_note) = reserved_cpus(&env.cpu, cpus);
        let mut exempt: Vec<String> = EXEMPT.iter().map(|s| s.to_string()).collect();
        exempt.extend(extra.iter().map(|s| s.trim().to_string()));
        Policy {
            nice: NICE,
            reserved,
            exempt,
            cpu_note,
            nice_limit: nice_limit(),
        }
    }
}

/// Why a process is left alone (kept between sweeps by the daemon).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Exempt,
    Realtime,
    OwnNice,
    Other,
}

/// The session daemon's memory between sweeps: processes already looked
/// at, and how many sweeps ran.
#[derive(Debug, Default)]
pub struct Cache {
    pub left: HashMap<(u32, u64), Left>,
    pub sweeps: u64,
    /// The slices were looked at (systemctl runs once per studio session).
    pub slices_done: bool,
}

/// A sweep's counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sweep {
    pub shielded: usize,
    pub new: usize,
    pub given_back: usize,
}

fn realtime(dir: &Path) -> bool {
    tids(dir).iter().any(|t| {
        stat_of(&dir.join("task").join(t.to_string()))
            .is_some_and(|s| matches!(s.policy, 1 | 2 | 6))
    })
}

fn below(proc: &Path, pid: u32, top: u32) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if p == top {
            return true;
        }
        match stat_of(&proc.join(p.to_string())) {
            Some(s) if s.ppid > 1 => p = s.ppid,
            _ => return false,
        }
    }
    false
}

/// The shielded ancestor of `pid` (its index in `procs`), when one of
/// its parents up the tree was shielded.
fn shielded_parent(proc: &Path, pid: u32, procs: &[Proc]) -> Option<usize> {
    let mut p = stat_of(&proc.join(pid.to_string()))?.ppid;
    for _ in 0..64 {
        if p <= 1 {
            return None;
        }
        let s = stat_of(&proc.join(p.to_string()))?;
        if let Some(i) = procs.iter().position(|x| x.pid == p && x.start == s.start) {
            return Some(i);
        }
        p = s.ppid;
    }
    None
}

fn without(mask: &[usize], reserved: &[usize]) -> Vec<usize> {
    mask.iter()
        .copied()
        .filter(|c| !reserved.contains(c))
        .collect()
}

/// Lower one process thread by thread; `orig` are the values it had
/// before shielding (its own, or a shielded parent's it inherited).
fn lower(
    dir: &Path,
    pid: u32,
    start: u64,
    comm: &str,
    orig: (i32, Vec<usize>),
    pol: &Policy,
    sys: &mut dyn Sys,
) -> Proc {
    let set_mask = if pol.reserved.is_empty() {
        Vec::new()
    } else {
        let m = without(&orig.1, &pol.reserved);
        if m.is_empty() || m == orig.1 {
            Vec::new()
        } else {
            m
        }
    };
    let mut p = Proc {
        pid,
        start,
        comm: comm.to_string(),
        nice: orig.0,
        mask: orig.1,
        set_mask,
        threads: Vec::new(),
    };
    for tid in tids(dir) {
        let td = dir.join("task").join(tid.to_string());
        let Some(s) = stat_of(&td) else { continue };
        let mut t = Thread {
            tid,
            ..Thread::default()
        };
        if (0..pol.nice).contains(&s.nice)
            && 20 - s.nice <= pol.nice_limit
            && sys.set_nice(tid, pol.nice)
        {
            t.nice = Some((s.nice, pol.nice));
        }
        if !pol.reserved.is_empty() {
            if let Some(m) = mask_of(&td) {
                let new = without(&m, &pol.reserved);
                if !new.is_empty() && new != m && sys.set_affinity(tid, &new) {
                    t.mask = Some((m, new));
                }
            }
        }
        if t.nice.is_some() || t.mask.is_some() {
            p.threads.push(t);
        }
    }
    p
}

/// Put one process back. Threads recorded get their own values back when
/// they still have the ones set; threads started later (they inherited
/// the shielded values) get the process's values from before. Returns how
/// many threads changed.
fn raise(dir: &Path, p: &Proc, st_nice: i32, sys: &mut dyn Sys) -> usize {
    let mut n = 0;
    for tid in tids(dir) {
        let td = dir.join("task").join(tid.to_string());
        let Some(s) = stat_of(&td) else { continue };
        let rec = p.threads.iter().find(|t| t.tid == tid);
        let nice_back = match rec.and_then(|t| t.nice) {
            Some((before, set)) => (s.nice == set).then_some(before),
            None if rec.is_none() && s.nice == st_nice && p.nice < st_nice => Some(p.nice),
            None => None,
        };
        let mut changed = false;
        if let Some(v) = nice_back {
            changed |= sys.set_nice(tid, v);
        }
        let now = mask_of(&td);
        let mask_back = match rec.and_then(|t| t.mask.as_ref()) {
            Some((before, set)) => (now.as_ref() == Some(set)).then(|| before.clone()),
            None if rec.is_none()
                && !p.set_mask.is_empty()
                && now.as_ref() == Some(&p.set_mask) =>
            {
                Some(p.mask.clone())
            }
            None => None,
        };
        if let Some(m) = mask_back {
            changed |= sys.set_affinity(tid, &m);
        }
        n += usize::from(changed);
    }
    n
}

/// The user manager's slices to the low weight (recorded first).
fn lower_slices(env: &Env, st: &mut State, sys: &mut dyn Sys) {
    let Some(dir) = env.user_cgroup.clone() else {
        if env.only_under.is_none() {
            note(st, "no systemd user manager: desktop programs are reniced and kept off the audio core only");
        }
        return;
    };
    for slice in SLICES {
        if st.slices.iter().any(|s| s.0 == *slice) || !dir.join(slice).is_dir() {
            continue;
        }
        let Some(before) = sys.slice_weight(env, slice) else {
            continue;
        };
        let set = WEIGHT.to_string();
        if before == set {
            continue;
        }
        st.slices
            .push((slice.to_string(), before.clone(), set.clone()));
        let _ = st.save(env);
        if !sys.set_slice_weight(env, slice, &set) {
            st.slices.retain(|s| s.0 != *slice);
            note(st, &format!("{slice}: the CPU weight could not be set"));
        }
    }
}

fn note(st: &mut State, line: &str) {
    if !st.notes.iter().any(|n| n == line) {
        st.notes.push(line.to_string());
    }
}

fn write_marker(env: &Env, st: &State, online: &[usize]) {
    if let Some(m) = &env.marker {
        let desktop = without(online, &st.reserved);
        let text = format!(
            "nice={}\nreserved={}\ndesktop={}\n",
            st.nice,
            show_list(&st.reserved),
            if st.reserved.is_empty() {
                String::new()
            } else {
                show_list(&desktop)
            }
        );
        if read(m).as_deref() != Some(text.as_str()) {
            let _ = std::fs::write(m, text);
        }
    }
}

/// One sweep: lower the desktop programs not lowered yet, give an audio
/// program that inherited shielded values its own back, and lower the
/// slices once. Writes the state file before each change is made.
pub fn sweep(env: &Env, pol: &Policy, sys: &mut dyn Sys, cache: &mut Cache) -> Sweep {
    let mut st = State::load(&env.state).unwrap_or(State {
        nice: pol.nice,
        reserved: pol.reserved.clone(),
        ..State::default()
    });
    if st.procs.is_empty() && st.slices.is_empty() {
        st.nice = pol.nice;
        st.reserved = pol.reserved.clone();
    }
    if let Some(n) = &pol.cpu_note {
        note(&mut st, n);
    }
    if pol.nice_limit < 20 {
        note(
            &mut st,
            "nice left alone: this session could not give it back (RLIMIT_NICE; the audio group's limits allow it)",
        );
    }
    cache.sweeps += 1;
    let mut out = Sweep::default();
    let before = st.clone();
    if !cache.slices_done {
        lower_slices(env, &mut st, sys);
        cache.slices_done = true;
    }
    // Processes gone, or whose id was taken by another one, are forgotten.
    st.procs
        .retain(|p| stat_of(&env.proc.join(p.pid.to_string())).is_some_and(|s| s.start == p.start));
    let me_parent = stat_of(&env.proc.join(env.me.to_string())).map_or(0, |s| s.ppid);
    let recheck = cache.sweeps % 5 == 0;
    let known: HashSet<(u32, u64)> = st.procs.iter().map(|p| (p.pid, p.start)).collect();
    let alive: HashSet<u32> = pids(&env.proc).into_iter().collect();
    cache.left.retain(|(pid, _), _| alive.contains(pid));
    let mut list: Vec<u32> = alive.iter().copied().collect();
    list.sort_unstable();
    for pid in list {
        if pid == env.me || pid == me_parent {
            continue;
        }
        let dir = env.proc.join(pid.to_string());
        let Some(s) = stat_of(&dir) else { continue };
        if s.state == 'Z' || s.state == 'X' {
            continue;
        }
        let key = (pid, s.start);
        if known.contains(&key) {
            if recheck && realtime(&dir) {
                // It became an audio program (a JACK client started).
                if let Some(i) = st.procs.iter().position(|p| p.pid == pid) {
                    let p = st.procs.remove(i);
                    raise(&dir, &p, st.nice, sys);
                    out.given_back += 1;
                    cache.left.insert(key, Left::Realtime);
                }
            }
            continue;
        }
        if cache.left.contains_key(&key) {
            continue;
        }
        if uid_of(&dir) != Some(env.uid) {
            cache.left.insert(key, Left::Other);
            continue;
        }
        if let Some(top) = env.only_under {
            if !below(&env.proc, pid, top) || pid == top {
                continue;
            }
        }
        let (comm, argv0) = names_of(&dir);
        let parent = shielded_parent(&env.proc, pid, &st.procs);
        let exempt = matches(&comm, &pol.exempt) || matches(&argv0, &pol.exempt);
        let rt = !exempt && realtime(&dir);
        if exempt || rt {
            // Started by a shielded program: it inherited the lowered
            // values; give it the ones from before.
            if let Some(i) = parent {
                let a = &st.procs[i];
                let p = Proc {
                    threads: Vec::new(),
                    ..a.clone()
                };
                if raise(&dir, &p, st.nice, sys) > 0 {
                    out.given_back += 1;
                }
            }
            cache
                .left
                .insert(key, if exempt { Left::Exempt } else { Left::Realtime });
            continue;
        }
        let orig = match parent {
            Some(i) if s.nice == st.nice => (st.procs[i].nice, st.procs[i].mask.clone()),
            _ => {
                if s.nice < 0 {
                    cache.left.insert(key, Left::OwnNice);
                    continue;
                }
                (s.nice, mask_of(&dir).unwrap_or_else(|| online(&env.cpu)))
            }
        };
        // Recorded before it is changed, so a crash halfway can be undone.
        let rec = Proc {
            pid,
            start: s.start,
            comm: comm.clone(),
            nice: orig.0,
            mask: orig.1.clone(),
            set_mask: if st.reserved.is_empty() {
                Vec::new()
            } else {
                without(&orig.1, &st.reserved)
            },
            threads: Vec::new(),
        };
        st.procs.push(rec);
        let _ = st.save(env);
        let p = lower(&dir, pid, s.start, &comm, orig, pol, sys);
        let last = st.procs.len() - 1;
        st.procs[last] = p;
        out.new += 1;
    }
    out.shielded = st.procs.len();
    if st != before || !env.state.exists() {
        let _ = st.save(env);
    }
    write_marker(env, &st, &online(&env.cpu));
    out
}

/// Put back everything the state file records and remove it. Returns the
/// lines for the log (empty when nothing was shielded).
pub fn restore(env: &Env, sys: &mut dyn Sys) -> Vec<String> {
    if let Some(m) = &env.marker {
        let _ = std::fs::remove_file(m);
    }
    let Some(st) = State::load(&env.state) else {
        let _ = std::fs::remove_file(&env.state);
        return Vec::new();
    };
    let mut lines = Vec::new();
    let mut back = 0;
    for p in &st.procs {
        let dir = env.proc.join(p.pid.to_string());
        if stat_of(&dir).is_some_and(|s| s.start == p.start) {
            raise(&dir, p, st.nice, sys);
            back += 1;
        }
    }
    // Programs the shielded ones started after the last sweep.
    if !st.procs.is_empty() {
        for pid in pids(&env.proc) {
            let dir = env.proc.join(pid.to_string());
            let Some(s) = stat_of(&dir) else { continue };
            if st.procs.iter().any(|p| p.pid == pid && p.start == s.start) {
                continue;
            }
            if let Some(i) = shielded_parent(&env.proc, pid, &st.procs) {
                let p = Proc {
                    threads: Vec::new(),
                    ..st.procs[i].clone()
                };
                if raise(&dir, &p, st.nice, sys) > 0 {
                    back += 1;
                }
            }
        }
    }
    if back > 0 {
        lines.push(format!(
            "shield: {back} desktop programs have their own priority and CPUs again"
        ));
    }
    for (slice, before, set) in &st.slices {
        let now = sys.slice_weight(env, slice);
        if now.as_deref() != Some(set.as_str()) {
            lines.push(format!(
                "shield: {slice} CPU weight changed meanwhile; left as it is"
            ));
        } else if sys.set_slice_weight(env, slice, before) {
            lines.push(format!(
                "shield: {slice} CPU weight {} again",
                if before.is_empty() {
                    "systemd's default"
                } else {
                    before
                }
            ));
        } else {
            lines.push(format!("shield: {slice} CPU weight could not be put back"));
        }
    }
    let _ = std::fs::remove_file(&env.state);
    lines
}

/// Lines for `niructl studio status` and `nirux audio check`.
pub fn describe(env: &Env) -> Vec<String> {
    let Some(st) = State::load(&env.state) else {
        return vec!["shield: off".into()];
    };
    let mut lines = vec![format!(
        "shield: on; {} desktop programs at nice {}{}",
        st.procs.len(),
        st.nice,
        if st.reserved.is_empty() {
            String::new()
        } else {
            format!(", kept off CPU {} (audio core)", show_list(&st.reserved))
        }
    )];
    for (slice, before, set) in &st.slices {
        lines.push(format!(
            "shield: {slice} CPU weight {set} (was {})",
            if before.is_empty() { "100" } else { before }
        ));
    }
    for n in &st.notes {
        lines.push(format!("shield: {n}"));
    }
    lines
}

/// `niructl studio shield [status|apply|restore]`: the shield by hand,
/// without an X display (tests, and `nirux audio check`). `apply` is one
/// sweep (studio mode's own sweeps come from the session daemon).
pub fn command(args: &[String]) -> std::result::Result<(), String> {
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let env = Env::system(&display);
    let what = args.first().map(String::as_str).unwrap_or("status");
    let cfg = crate::config::Config::load()
        .map(|c| c.studio)
        .unwrap_or_default();
    let lines = match what {
        "status" => describe(&env),
        "apply" => {
            let _g = lock(&env);
            let pol = Policy::new(&env, &cfg.shield_cpus, &cfg.shield_exempt);
            let mut c = Cache::default();
            let s = sweep(&env, &pol, &mut Real, &mut c);
            let mut l = vec![format!(
                "shield: {} desktop programs lowered ({} now)",
                s.shielded, s.new
            )];
            l.extend(describe(&env).into_iter().skip(1));
            l
        }
        "restore" => {
            let _g = lock(&env);
            let l = restore(&env, &mut Real);
            if l.is_empty() {
                vec!["shield: nothing to put back".into()]
            } else {
                l
            }
        }
        _ => return Err("usage: niructl studio shield [status|apply|restore]".into()),
    };
    for l in lines {
        println!("{l}");
    }
    Ok(())
}

// ── Tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake /proc, sysfs and cgroup tree in a temporary folder.
    struct Fake {
        root: PathBuf,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn stat_line(pid: u32, comm: &str, ppid: u32, nice: i32, start: u64, policy: u32) -> String {
        // pid (comm) state ppid pgrp session tty tpgid flags minflt cminflt
        // majflt cmajflt utime stime cutime cstime priority nice threads
        // itrealvalue starttime vsize rss ... policy is field 41.
        let mut f: Vec<String> = vec!["S".into(), ppid.to_string()];
        f.extend((5..=18).map(|_| "0".to_string()));
        f.push(nice.to_string()); // 19
        f.push("1".into()); // 20
        f.push("0".into()); // 21
        f.push(start.to_string()); // 22
        f.extend((23..=40).map(|_| "0".to_string()));
        f.push(policy.to_string()); // 41
        format!("{pid} ({comm}) {}\n", f.join(" "))
    }

    impl Fake {
        fn new(tag: &str, cpus: usize, smt: bool) -> Fake {
            let root = std::env::temp_dir().join(format!(
                "niruwm-shield-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            let cpu = root.join("sys/devices/system/cpu");
            std::fs::create_dir_all(&cpu).unwrap();
            std::fs::write(cpu.join("online"), format!("0-{}", cpus - 1)).unwrap();
            let cores = if smt { cpus / 2 } else { cpus };
            for id in 0..cpus {
                let d = cpu.join(format!("cpu{id}"));
                std::fs::create_dir_all(d.join("topology")).unwrap();
                std::fs::create_dir_all(d.join("cache/index3")).unwrap();
                std::fs::create_dir_all(d.join("cpufreq")).unwrap();
                let core = id % cores;
                let sib = if smt {
                    format!("{core},{}", core + cores)
                } else {
                    core.to_string()
                };
                std::fs::write(d.join("topology/thread_siblings_list"), sib).unwrap();
                std::fs::write(
                    d.join("cache/index3/shared_cpu_list"),
                    format!("0-{}", cpus - 1),
                )
                .unwrap();
                std::fs::write(d.join("cpufreq/cpuinfo_max_freq"), "4000000").unwrap();
            }
            for s in ["app.slice", "background.slice", "session.slice"] {
                let d = root.join("cgroup").join(s);
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("cpu.weight"), "100\n").unwrap();
            }
            std::fs::create_dir_all(root.join("proc")).unwrap();
            Fake { root }
        }

        fn env(&self) -> Env {
            Env {
                proc: self.root.join("proc"),
                cpu: self.root.join("sys/devices/system/cpu"),
                user_cgroup: Some(self.root.join("cgroup")),
                state: self.root.join("shield.state"),
                marker: Some(self.root.join("marker")),
                uid: 1000,
                me: 1,
                only_under: None,
            }
        }

        /// A process with threads (tid, nice, policy) on CPUs `mask`.
        fn process(
            &self,
            pid: u32,
            comm: &str,
            ppid: u32,
            uid: u32,
            threads: &[(u32, i32, u32)],
            mask: &str,
        ) {
            let d = self.root.join("proc").join(pid.to_string());
            std::fs::create_dir_all(d.join("task")).unwrap();
            let status = |m: &str| {
                format!(
                    "Name:\t{comm}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nCpus_allowed_list:\t{m}\n"
                )
            };
            let main = threads.first().copied().unwrap_or((pid, 0, 0));
            std::fs::write(
                d.join("stat"),
                stat_line(pid, comm, ppid, main.1, 1000 + pid as u64, main.2),
            )
            .unwrap();
            std::fs::write(d.join("status"), status(mask)).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(d.join("cmdline"), format!("/usr/bin/{comm}\0--flag\0")).unwrap();
            for (tid, nice, policy) in threads {
                let t = d.join("task").join(tid.to_string());
                std::fs::create_dir_all(&t).unwrap();
                std::fs::write(
                    t.join("stat"),
                    stat_line(*tid, comm, ppid, *nice, 1000 + pid as u64, *policy),
                )
                .unwrap();
                std::fs::write(t.join("status"), status(mask)).unwrap();
            }
        }

        fn gone(&self, pid: u32) {
            let _ = std::fs::remove_dir_all(self.root.join("proc").join(pid.to_string()));
        }

        fn weight(&self, slice: &str) -> String {
            std::fs::read_to_string(self.root.join("cgroup").join(slice).join("cpu.weight"))
                .unwrap()
                .trim()
                .to_string()
        }
    }

    /// The fake system calls write the new values into the fake /proc.
    struct FakeSys {
        proc: PathBuf,
        cgroup: PathBuf,
        calls: Vec<String>,
    }

    impl FakeSys {
        fn new(f: &Fake) -> FakeSys {
            FakeSys {
                proc: f.root.join("proc"),
                cgroup: f.root.join("cgroup"),
                calls: Vec::new(),
            }
        }

        fn task_dir(&self, tid: u32) -> Option<PathBuf> {
            for pid in pids(&self.proc) {
                let t = self
                    .proc
                    .join(pid.to_string())
                    .join("task")
                    .join(tid.to_string());
                if t.is_dir() {
                    return Some(t);
                }
            }
            None
        }
    }

    impl Sys for FakeSys {
        fn set_nice(&mut self, tid: u32, nice: i32) -> bool {
            let Some(t) = self.task_dir(tid) else {
                return false;
            };
            let text = std::fs::read_to_string(t.join("stat")).unwrap();
            let (head, rest) = text.split_at(text.rfind(')').unwrap() + 1);
            let mut f: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
            f[16] = nice.to_string();
            std::fs::write(t.join("stat"), format!("{head} {}\n", f.join(" "))).unwrap();
            self.calls.push(format!("nice {tid} {nice}"));
            true
        }

        fn set_affinity(&mut self, tid: u32, cpus: &[usize]) -> bool {
            let Some(t) = self.task_dir(tid) else {
                return false;
            };
            let text = std::fs::read_to_string(t.join("status")).unwrap();
            let out: Vec<String> = text
                .lines()
                .map(|l| {
                    if l.starts_with("Cpus_allowed_list:") {
                        format!("Cpus_allowed_list:\t{}", show_list(cpus))
                    } else {
                        l.to_string()
                    }
                })
                .collect();
            std::fs::write(t.join("status"), out.join("\n") + "\n").unwrap();
            self.calls.push(format!("mask {tid} {}", show_list(cpus)));
            true
        }

        fn slice_weight(&mut self, _env: &Env, slice: &str) -> Option<String> {
            std::fs::read_to_string(self.cgroup.join(slice).join("cpu.weight"))
                .ok()
                .map(|s| s.trim().to_string())
        }

        fn set_slice_weight(&mut self, _env: &Env, slice: &str, value: &str) -> bool {
            let v = if value.is_empty() { "100" } else { value };
            self.calls.push(format!("weight {slice} {v}"));
            std::fs::write(self.cgroup.join(slice).join("cpu.weight"), v).is_ok()
        }
    }

    fn thread_nice(f: &Fake, pid: u32, tid: u32) -> i32 {
        let t = f
            .root
            .join("proc")
            .join(pid.to_string())
            .join("task")
            .join(tid.to_string());
        stat_of(&t).unwrap().nice
    }

    fn thread_mask(f: &Fake, pid: u32, tid: u32) -> String {
        let t = f
            .root
            .join("proc")
            .join(pid.to_string())
            .join("task")
            .join(tid.to_string());
        show_list(&mask_of(&t).unwrap())
    }

    fn desktop(f: &Fake, all: &str) {
        // The desktop: a mail program with a thread that had nice 5 of
        // its own, a terminal, a browser in app.slice.
        f.process(
            200,
            "thunderbird",
            100,
            1000,
            &[(200, 0, 0), (201, 5, 0), (202, 0, 0)],
            all,
        );
        f.process(300, "kitty", 100, 1000, &[(300, 0, 0)], all);
        f.process(400, "helium", 100, 1000, &[(400, 0, 0), (401, 0, 0)], all);
        // The audio side and the session.
        f.process(
            500,
            "pipewire",
            100,
            1000,
            &[(500, 0, 0), (501, -11, 1)],
            all,
        );
        f.process(510, "wireplumber", 100, 1000, &[(510, 0, 0)], all);
        f.process(
            520,
            "nirudaw",
            100,
            1000,
            &[(520, 0, 0), (521, 0, 1), (522, 0, 1)],
            all,
        );
        f.process(530, "reaper", 100, 1000, &[(530, 0, 0)], all);
        // A JACK client that is not on any list: it has a real-time thread.
        f.process(540, "mysynth", 100, 1000, &[(540, 0, 0), (541, 0, 1)], all);
        // Someone gave this one a negative nice.
        f.process(550, "game", 100, 1000, &[(550, -5, 0)], all);
        f.process(560, "niruwm", 100, 1000, &[(560, 0, 0)], all);
        // Another user's process.
        f.process(600, "sshd", 1, 0, &[(600, 0, 0)], all);
        f.process(100, "bash", 1, 1000, &[(100, 0, 0)], all);
    }

    #[test]
    fn stat_lines_are_read() {
        let s = parse_stat(&stat_line(42, "a) b", 7, -3, 12345, 1)).unwrap();
        assert_eq!(
            s,
            Stat {
                state: 'S',
                ppid: 7,
                nice: -3,
                start: 12345,
                policy: 1
            }
        );
    }

    #[test]
    fn names_match_with_stars_and_any_case() {
        let p: Vec<String> = ["pipewire*", "*.exe", "REAPER", "*jack*"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(matches("pipewire-pulse", &p));
        assert!(matches("vst3host.EXE", &p));
        assert!(matches("reaper", &p));
        assert!(matches("a2jack-bridge", &p));
        assert!(!matches("thunderbird", &p));
        assert!(!matches("", &p));
    }

    #[test]
    fn the_default_list_keeps_every_daw() {
        let p: Vec<String> = EXEMPT.iter().map(|s| s.to_string()).collect();
        for daw in ["nirudaw", "reaper", "ml-studio", "ardour", "bitwig-studio"] {
            assert!(matches(daw, &p), "{daw} is exempt");
        }
        assert!(!matches("helium", &p));
    }

    #[test]
    fn the_audio_core_follows_the_topology() {
        // 6 cores / 12 threads (othala): core 0 with its sibling 6.
        let f = Fake::new("topo12", 12, true);
        let (v, note) = reserved_cpus(&f.env().cpu, "auto");
        assert_eq!((v, note), (vec![0, 6], None));
        // 6 cores, no SMT (studio): cpu 0, 5 left for the desktop.
        let f = Fake::new("topo6", 6, false);
        assert_eq!(reserved_cpus(&f.env().cpu, "auto").0, vec![0]);
        // 2 cores / 4 threads: nothing is kept free.
        let f = Fake::new("topo4", 4, true);
        let (v, note) = reserved_cpus(&f.env().cpu, "auto");
        assert!(v.is_empty());
        assert!(note.unwrap().contains("2 cores"));
        // Off, and a list.
        let f = Fake::new("topo8", 8, false);
        assert!(reserved_cpus(&f.env().cpu, "off").0.is_empty());
        assert_eq!(reserved_cpus(&f.env().cpu, "2-3").0, vec![2, 3]);
        assert!(reserved_cpus(&f.env().cpu, "0-6").0.is_empty());
    }

    #[test]
    fn the_state_round_trips() {
        let st = State {
            nice: 10,
            reserved: vec![0, 6],
            slices: vec![("app.slice".into(), "".into(), "20".into())],
            procs: vec![Proc {
                pid: 7,
                start: 99,
                comm: "odd|name".into(),
                nice: 0,
                mask: vec![0, 1, 2, 3],
                set_mask: vec![1, 2, 3],
                threads: vec![
                    Thread {
                        tid: 7,
                        nice: Some((0, 10)),
                        mask: Some((vec![0, 1, 2, 3], vec![1, 2, 3])),
                    },
                    Thread {
                        tid: 8,
                        nice: None,
                        mask: Some((vec![0, 1], vec![1])),
                    },
                ],
            }],
            notes: vec!["a note".into()],
        };
        let back = State::parse(&st.format()).unwrap();
        assert_eq!(back.procs[0].comm, "odd_name");
        let mut want = st.clone();
        want.procs[0].comm = "odd_name".into();
        assert_eq!(back, want);
        assert!(State::parse("nice=10\n").is_none());
    }

    #[test]
    fn desktop_programs_are_lowered_and_put_back_exactly() {
        let f = Fake::new("apply", 12, true);
        desktop(&f, "0-11");
        let env = f.env();
        let pol = Policy {
            nice_limit: 39,
            ..Policy::new(&env, "auto", &[])
        };
        let mut sys = FakeSys::new(&f);
        let mut cache = Cache::default();
        let s = sweep(&env, &pol, &mut sys, &mut cache);
        // thunderbird, kitty, helium and the shell that started them.
        assert_eq!(s.shielded, 4, "{:?}", sys.calls);
        assert_eq!(thread_nice(&f, 200, 200), 10);
        assert_eq!(thread_nice(&f, 200, 201), 10);
        assert_eq!(thread_mask(&f, 200, 202), "1-5,7-11");
        assert_eq!(thread_mask(&f, 400, 401), "1-5,7-11");
        // Left alone: the sound system, the DAWs, a real-time client, a
        // negative nice, the WM, another user.
        for (pid, tid) in [
            (500, 500),
            (510, 510),
            (520, 520),
            (530, 530),
            (540, 540),
            (550, 550),
            (560, 560),
            (600, 600),
        ] {
            assert_eq!(thread_mask(&f, pid, tid), "0-11", "{pid}");
        }
        assert_eq!(thread_nice(&f, 550, 550), -5);
        assert_eq!(thread_nice(&f, 540, 540), 0);
        // The slices.
        assert_eq!(f.weight("app.slice"), "20");
        assert_eq!(f.weight("background.slice"), "20");
        assert_eq!(f.weight("session.slice"), "100");
        let lines = describe(&env);
        assert!(
            lines[0].contains("4 desktop programs at nice 10"),
            "{lines:?}"
        );
        assert!(lines[0].contains("CPU 0,6"), "{lines:?}");
        assert!(std::fs::read_to_string(env.marker.as_ref().unwrap())
            .unwrap()
            .contains("desktop=1-5,7-11"));
        // A second sweep changes nothing.
        let calls = sys.calls.len();
        let s2 = sweep(&env, &pol, &mut sys, &mut cache);
        assert_eq!((s2.new, s2.shielded), (0, 4));
        assert_eq!(sys.calls.len(), calls);
        // Restore: every value as it was, the slices too, no state left.
        let lines = restore(&env, &mut sys);
        assert!(
            lines.iter().any(|l| l.contains("4 desktop programs")),
            "{lines:?}"
        );
        assert_eq!(thread_nice(&f, 200, 200), 0);
        assert_eq!(thread_nice(&f, 200, 201), 5);
        assert_eq!(thread_mask(&f, 200, 202), "0-11");
        assert_eq!(thread_mask(&f, 400, 401), "0-11");
        assert_eq!(f.weight("app.slice"), "100");
        assert!(!env.state.exists());
        assert!(!env.marker.as_ref().unwrap().exists());
        // Restoring again is harmless.
        assert!(restore(&env, &mut sys).is_empty());
    }

    #[test]
    fn values_changed_meanwhile_are_left_and_gone_programs_forgotten() {
        let f = Fake::new("meanwhile", 12, true);
        desktop(&f, "0-11");
        let env = f.env();
        let pol = Policy {
            nice_limit: 39,
            ..Policy::new(&env, "auto", &[])
        };
        let mut sys = FakeSys::new(&f);
        sweep(&env, &pol, &mut sys, &mut Cache::default());
        // Someone reniced kitty to 15 and pinned a mail thread meanwhile;
        // the browser quit; the app slice weight was changed by hand.
        sys.set_nice(300, 15);
        sys.set_affinity(202, &[3]);
        f.gone(400);
        std::fs::write(f.root.join("cgroup/app.slice/cpu.weight"), "50").unwrap();
        let lines = restore(&env, &mut sys);
        assert_eq!(thread_nice(&f, 300, 300), 15);
        assert_eq!(thread_mask(&f, 200, 202), "3");
        assert_eq!(thread_nice(&f, 200, 202), 0);
        assert_eq!(f.weight("app.slice"), "50");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("app.slice CPU weight changed meanwhile")),
            "{lines:?}"
        );
        assert_eq!(f.weight("background.slice"), "100");
    }

    #[test]
    fn programs_started_later_are_lowered_and_audio_ones_get_their_values_back() {
        let f = Fake::new("later", 12, true);
        desktop(&f, "0-11");
        let env = f.env();
        let pol = Policy {
            nice_limit: 39,
            ..Policy::new(&env, "auto", &[])
        };
        let mut sys = FakeSys::new(&f);
        let mut cache = Cache::default();
        sweep(&env, &pol, &mut sys, &mut cache);
        // The terminal (shielded) starts REAPER and a compiler: both
        // inherit nice 10 and the shielded CPUs.
        f.process(
            700,
            "reaper",
            300,
            1000,
            &[(700, 10, 0), (701, 10, 0)],
            "1-5,7-11",
        );
        f.process(710, "cc1", 300, 1000, &[(710, 10, 0)], "1-5,7-11");
        // A thread the mail program started after the sweep.
        let t = f.root.join("proc/200/task/203");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(
            t.join("stat"),
            stat_line(203, "thunderbird", 100, 10, 1200, 0),
        )
        .unwrap();
        std::fs::write(
            t.join("status"),
            "Uid:\t1000\nCpus_allowed_list:\t1-5,7-11\n",
        )
        .unwrap();
        let s = sweep(&env, &pol, &mut sys, &mut cache);
        assert_eq!(s.new, 1);
        assert_eq!(s.given_back, 1);
        assert_eq!(thread_nice(&f, 700, 701), 0);
        assert_eq!(thread_mask(&f, 700, 700), "0-11");
        // The compiler is recorded with its parent's values from before.
        let st = State::load(&env.state).unwrap();
        let cc = st.procs.iter().find(|p| p.pid == 710).unwrap();
        assert_eq!((cc.nice, show_list(&cc.mask)), (0, "0-11".into()));
        restore(&env, &mut sys);
        assert_eq!(thread_nice(&f, 710, 710), 0);
        assert_eq!(thread_mask(&f, 710, 710), "0-11");
        assert_eq!(thread_nice(&f, 200, 203), 0);
        assert_eq!(thread_mask(&f, 200, 203), "0-11");
    }

    #[test]
    fn a_program_that_turns_real_time_is_given_back() {
        let f = Fake::new("turns-rt", 6, false);
        desktop(&f, "0-5");
        let env = f.env();
        let pol = Policy {
            nice_limit: 39,
            ..Policy::new(&env, "auto", &[])
        };
        let mut sys = FakeSys::new(&f);
        let mut cache = Cache::default();
        sweep(&env, &pol, &mut sys, &mut cache);
        assert_eq!(thread_mask(&f, 300, 300), "1-5");
        // kitty's child process became a JACK client: simulate by giving
        // kitty a real-time thread.
        let t = f.root.join("proc/300/task/301");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("stat"), stat_line(301, "kitty", 100, 10, 1300, 1)).unwrap();
        std::fs::write(t.join("status"), "Uid:\t1000\nCpus_allowed_list:\t1-5\n").unwrap();
        let mut given = 0;
        for _ in 0..5 {
            given += sweep(&env, &pol, &mut sys, &mut cache).given_back;
        }
        assert_eq!(given, 1);
        assert_eq!(thread_nice(&f, 300, 300), 0);
        assert_eq!(thread_mask(&f, 300, 300), "0-5");
        // And it is not lowered again.
        sweep(&env, &pol, &mut sys, &mut cache);
        assert_eq!(thread_nice(&f, 300, 300), 0);
    }

    #[test]
    fn without_systemd_only_nice_and_cpus_change() {
        let f = Fake::new("void", 4, true);
        desktop(&f, "0-3");
        let mut env = f.env();
        env.user_cgroup = None;
        let pol = Policy {
            nice_limit: 39,
            ..Policy::new(&env, "auto", &["kitty".into()])
        };
        let mut sys = FakeSys::new(&f);
        sweep(&env, &pol, &mut sys, &mut Cache::default());
        // 2 cores: no CPUs kept free; kitty is exempt by the setting.
        assert_eq!(thread_mask(&f, 200, 200), "0-3");
        assert_eq!(thread_nice(&f, 200, 200), 10);
        assert_eq!(thread_nice(&f, 300, 300), 0);
        assert_eq!(f.weight("app.slice"), "100");
        let lines = describe(&env).join("\n");
        assert!(lines.contains("no systemd user manager"), "{lines}");
        assert!(lines.contains("not kept free on 2 cores"), "{lines}");
        restore(&env, &mut sys);
        assert_eq!(thread_nice(&f, 200, 200), 0);
    }

    #[test]
    fn without_the_nice_limit_nothing_is_reniced() {
        let f = Fake::new("nolimit", 12, true);
        desktop(&f, "0-11");
        let env = f.env();
        let pol = Policy {
            nice_limit: 0,
            ..Policy::new(&env, "auto", &[])
        };
        let mut sys = FakeSys::new(&f);
        sweep(&env, &pol, &mut sys, &mut Cache::default());
        assert_eq!(thread_nice(&f, 200, 200), 0);
        assert_eq!(thread_mask(&f, 200, 200), "1-5,7-11");
        assert!(describe(&env).join("\n").contains("RLIMIT_NICE"));
        restore(&env, &mut sys);
        assert_eq!(thread_mask(&f, 200, 200), "0-11");
    }

    #[test]
    fn a_state_left_by_a_crash_is_put_back_once() {
        let f = Fake::new("crash", 12, true);
        desktop(&f, "0-11");
        let env = f.env();
        let pol = Policy {
            nice_limit: 39,
            ..Policy::new(&env, "auto", &[])
        };
        let mut sys = FakeSys::new(&f);
        sweep(&env, &pol, &mut sys, &mut Cache::default());
        // The daemon died; a new one starts with studio mode off. A pid
        // was reused by another program meanwhile.
        f.gone(300);
        f.process(300, "other", 100, 1000, &[(300, 10, 0)], "1-5,7-11");
        let text = std::fs::read_to_string(f.root.join("proc/300/stat")).unwrap();
        std::fs::write(
            f.root.join("proc/300/stat"),
            text.replace(" 1300 ", " 9999 "),
        )
        .unwrap();
        let lines = restore(&env, &mut sys);
        assert!(!lines.is_empty());
        assert_eq!(thread_nice(&f, 200, 200), 0);
        // The reused pid is not the process that was lowered, but it is a
        // child of the shielded shell with the shielded values: given back.
        assert_eq!(thread_nice(&f, 300, 300), 0);
        assert!(restore(&env, &mut sys).is_empty());
    }
}
